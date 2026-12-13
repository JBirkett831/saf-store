//! PackageKit over the system D-Bus (`org.freedesktop.PackageKit`).
//!
//! Each job is a transaction: `CreateTransaction`, a match rule for its
//! signals, `SetHints` (interactive, so polkit asks through Safyre's
//! password drop when it must ask at all), the method, then signals until
//! `Finished` or `Destroy`.
//!
//! Enum numbers are PackageKit's (lib/packagekit-glib2/pk-enum.h); a
//! filter or flag set is a bitfield of `1 << value`.

use std::collections::HashMap;

use zbus::{
    MatchRule, Message,
    blocking::{Connection, Proxy},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use super::{Packages, PkError, Step, TAG};
use crate::catalog::{App, PkgId, mark_installed, merge};

const SERVICE: &str = "org.freedesktop.PackageKit";
const ROOT: &str = "/org/freedesktop/PackageKit";
const TX: &str = "org.freedesktop.PackageKit.Transaction";

/// PkFilterEnum NONE = 1, INSTALLED = 2.
const FILTER_NONE: u64 = 1 << 1;
const FILTER_INSTALLED: u64 = 1 << 2;
/// PkTransactionFlagEnum ONLY_TRUSTED = 1.
const ONLY_TRUSTED: u64 = 1 << 1;
/// PkExitEnum SUCCESS = 1, CANCELLED = 3.
const EXIT_SUCCESS: u32 = 1;
const EXIT_CANCELLED: u32 = 3;
/// PkErrorEnum TRANSACTION_CANCELLED = 17, NOT_AUTHORIZED = 48.
const ERROR_CANCELLED: u32 = 17;
const ERROR_NOT_AUTHORIZED: u32 = 48;
/// PkNetworkEnum OFFLINE = 1.
const NETWORK_OFFLINE: u32 = 1;
/// PkStatusEnum WAIT = 1 (queued behind another job).
const STATUS_WAIT: u32 = 1;
/// `Percentage` when PackageKit can't tell.
const PERCENT_UNKNOWN: u32 = 101;

pub struct DbusPk {
    conn: Connection,
    tag: String,
}

impl DbusPk {
    pub fn new() -> Result<DbusPk, PkError> {
        let conn = Connection::system().map_err(|e| failed("system bus", e))?;
        // Debug builds may look for another tag, to try the store before
        // any package carries `safyre-app`.
        let tag = if cfg!(debug_assertions) {
            std::env::var("SAF_STORE_TAG").unwrap_or_else(|_| TAG.into())
        } else {
            TAG.into()
        };
        Ok(DbusPk { conn, tag })
    }

    fn root(&self) -> Result<Proxy<'_>, PkError> {
        Proxy::new(&self.conn, SERVICE, ROOT, SERVICE).map_err(|_| PkError::Busy)
    }

    /// Runs one transaction: `start` calls the method on it; every other
    /// signal goes to `on_signal`, progress to `on_step`.
    fn transaction(
        &self,
        hints: &[&str],
        start: impl FnOnce(&Proxy) -> zbus::Result<Message>,
        on_signal: impl FnMut(&str, &Message),
        on_step: &mut dyn FnMut(Step),
    ) -> Result<(), PkError> {
        let path: OwnedObjectPath = self
            .root()?
            .call("CreateTransaction", &())
            .map_err(|_| PkError::Busy)?;
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(SERVICE)
            .and_then(|b| b.path(path.clone()))
            .map(|b| b.build())
            .map_err(|e| failed("match rule", e))?;
        let messages = zbus::block_on(zbus::MessageStream::for_match_rule(
            rule,
            self.conn.inner(),
            None,
        ))
        .map_err(|_| PkError::Busy)?;
        let tx = Proxy::new(&self.conn, SERVICE, path, TX).map_err(|_| PkError::Busy)?;
        let mut all = vec!["interactive=true", "locale=en_US.UTF-8", "background=false"];
        all.extend_from_slice(hints);
        tx.call_method("SetHints", &(all,))
            .map_err(|e| failed("SetHints", e))?;
        start(&tx).map_err(refused)?;
        let events = Events::new(messages);
        drive(
            events,
            || tx.get_property::<u32>("Status").is_ok(),
            on_signal,
            on_step,
        )
    }

    fn job(&self, method: &str, id: &PkgId, on: &mut dyn FnMut(Step)) -> Result<(), PkError> {
        let ids = vec![id.to_id()];
        self.transaction(
            &[],
            |tx| match method {
                "InstallPackages" => tx.call_method(method, &(ONLY_TRUSTED, ids)),
                // allow_deps false: never take other apps with it;
                // autoremove true: take what was installed only for it.
                _ => tx.call_method(method, &(0u64, ids, false, true)),
            },
            |_, _| {},
            on,
        )
    }
}

/// `list` again after `restart` when it found nothing: Saf Store is
/// itself a Safyre app, so an empty answer means PackageKit is in a bad
/// state (seen when it starts while dnf is finishing an upgrade).
fn with_retry<T>(
    mut list: impl FnMut() -> Result<Vec<T>, PkError>,
    restart: impl FnOnce(),
) -> Result<Vec<T>, PkError> {
    match list() {
        Ok(v) if v.is_empty() => {
            restart();
            list()
        }
        r => r,
    }
}

impl DbusPk {
    /// Asks PackageKit to quit and waits (up to 20 s: it first lets
    /// finished jobs clear, about 10 s) for it to go; the
    /// next call starts a fresh one.
    fn restart(&self) {
        eprintln!("saf-store: PackageKit found no Safyre apps; restarting it");
        let _ = self.root().map(|r| r.call_method("SuggestDaemonQuit", &()));
        let Ok(bus) = zbus::blocking::fdo::DBusProxy::new(&self.conn) else {
            return;
        };
        let name = zbus::names::BusName::try_from(SERVICE).expect("valid name");
        for _ in 0..200 {
            if !bus.name_has_owner(name.clone()).unwrap_or(false) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    fn list_once(&self) -> Result<Vec<App>, PkError> {
        let mut found = Vec::new();
        // Metadata at most an hour old, so a new app shows up soon.
        self.transaction(
            &["cache-age=3600"],
            |tx| tx.call_method("WhatProvides", &(FILTER_NONE, vec![self.tag.as_str()])),
            |member, msg| {
                if member == "Package"
                    && let Ok((_info, id, summary)) =
                        msg.body().deserialize::<(u32, String, String)>()
                    && let Some(id) = PkgId::parse(&id)
                {
                    let installed = id.data.starts_with("installed");
                    found.push((id, summary, installed));
                }
            },
            &mut |_| {},
        )?;
        let mut apps = merge(found);
        if apps.is_empty() {
            return Ok(apps);
        }
        // Installed is by name: a copy installed from the ISO's own repo,
        // or from before the app carried the tag, is installed too.
        let names: Vec<String> = apps.iter().map(|a| a.package.clone()).collect();
        let mut installed = Vec::new();
        self.transaction(
            &[],
            |tx| tx.call_method("Resolve", &(FILTER_INSTALLED, names)),
            |member, msg| {
                if member == "Package"
                    && let Ok((_info, id, _summary)) =
                        msg.body().deserialize::<(u32, String, String)>()
                    && let Some(id) = PkgId::parse(&id)
                {
                    installed.push(id);
                }
            },
            &mut |_| {},
        )?;
        for a in &mut apps {
            a.installed = false;
        }
        mark_installed(&mut apps, &installed);
        let ids: Vec<String> = apps.iter().map(|a| a.id.to_id()).collect();
        let mut descriptions = HashMap::new();
        // Descriptions are a nicety: the list stands without them.
        let _ = self.transaction(
            &[],
            |tx| tx.call_method("GetDetails", &(ids,)),
            |member, msg| {
                if member == "Details"
                    && let Ok(data) = msg.body().deserialize::<HashMap<String, OwnedValue>>()
                {
                    let text = |k: &str| {
                        data.get(k)
                            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                    };
                    // Its id says just "installed" where the list said
                    // "installed:<repo>": match by package name.
                    if let (Some(id), Some(d)) = (text("package-id"), text("description"))
                        && let Some(id) = PkgId::parse(&id)
                    {
                        descriptions.insert(id.name, d);
                    }
                }
            },
            &mut |_| {},
        );
        for a in &mut apps {
            if let Some(d) = descriptions.remove(&a.package) {
                a.description = d.split_whitespace().collect::<Vec<_>>().join(" ");
            }
        }
        Ok(apps)
    }
}

impl Packages for DbusPk {
    fn list(&self) -> Result<Vec<App>, PkError> {
        with_retry(|| self.list_once(), || self.restart())
    }

    fn online(&self) -> bool {
        self.root()
            .and_then(|p| {
                p.get_property::<u32>("NetworkState")
                    .map_err(|_| PkError::Busy)
            })
            .map(|n| n != NETWORK_OFFLINE)
            .unwrap_or(true)
    }

    fn install(&self, id: &PkgId, on: &mut dyn FnMut(Step)) -> Result<(), PkError> {
        self.job("InstallPackages", id, on)
    }

    fn remove(&self, id: &PkgId, on: &mut dyn FnMut(Step)) -> Result<(), PkError> {
        self.job("RemovePackages", id, on)
    }
}

/// What the signal loop sees next.
enum Event {
    Signal(Message),
    /// Nothing for [`QUIET`].
    Quiet,
    /// The bus connection ended.
    Gone,
}

/// Silence after which the store checks the transaction still exists.
const QUIET: std::time::Duration = std::time::Duration::from_secs(60);

/// A transaction's signals, with [`Event::Quiet`] after each quiet spell.
struct Events {
    stream: zbus::MessageStream,
}

impl Events {
    fn new(stream: zbus::MessageStream) -> Events {
        Events { stream }
    }
}

impl Iterator for Events {
    type Item = Event;

    fn next(&mut self) -> Option<Event> {
        use futures_lite::StreamExt as _;
        let stream = &mut self.stream;
        Some(zbus::block_on(futures_lite::future::or(
            async {
                match stream.next().await {
                    Some(Ok(m)) => Event::Signal(m),
                    _ => Event::Gone,
                }
            },
            async {
                async_io::Timer::after(QUIET).await;
                Event::Quiet
            },
        )))
    }
}

/// Follows one transaction's signals to its end: `Finished` (with any
/// `ErrorCode` before it) or `Destroy`. After a quiet spell `alive` is
/// asked; a transaction that's gone (PackageKit restarted) ends as Busy.
fn drive(
    events: impl Iterator<Item = Event>,
    mut alive: impl FnMut() -> bool,
    mut on_signal: impl FnMut(&str, &Message),
    on_step: &mut dyn FnMut(Step),
) -> Result<(), PkError> {
    let mut error = None;
    for ev in events {
        let msg = match ev {
            Event::Signal(m) => m,
            Event::Quiet if alive() => continue,
            Event::Quiet | Event::Gone => return Err(PkError::Busy),
        };
        let member = msg
            .header()
            .member()
            .map(|m| m.to_string())
            .unwrap_or_default();
        match member.as_str() {
            "ErrorCode" => {
                let (code, details): (u32, String) = msg
                    .body()
                    .deserialize()
                    .map_err(|e| failed("ErrorCode", e))?;
                error = Some(match code {
                    ERROR_CANCELLED | ERROR_NOT_AUTHORIZED => PkError::Cancelled,
                    _ => PkError::Failed(format!("error {code}: {details}")),
                });
            }
            "Finished" => {
                let (exit, _runtime): (u32, u32) = msg
                    .body()
                    .deserialize()
                    .map_err(|e| failed("Finished", e))?;
                return match (exit, error) {
                    (EXIT_SUCCESS, None) => Ok(()),
                    (_, Some(e)) => Err(e),
                    (EXIT_CANCELLED, None) => Err(PkError::Cancelled),
                    (exit, None) => Err(PkError::Failed(format!("exit {exit}"))),
                };
            }
            "Destroy" => return Err(error.unwrap_or(PkError::Busy)),
            "PropertiesChanged" => {
                let (_iface, changed, _gone): (String, HashMap<String, OwnedValue>, Vec<String>) =
                    msg.body()
                        .deserialize()
                        .map_err(|e| failed("PropertiesChanged", e))?;
                let get = |k: &str| changed.get(k).and_then(|v| u32::try_from(v).ok());
                if get("Status") == Some(STATUS_WAIT) {
                    on_step(Step::Waiting);
                }
                match get("Percentage") {
                    Some(PERCENT_UNKNOWN) => on_step(Step::Waiting),
                    Some(p) => on_step(Step::Percent(p.min(100) as u8)),
                    None => {}
                }
            }
            other => on_signal(other, &msg),
        }
    }
    Err(PkError::Busy)
}

fn failed(what: &str, e: impl std::fmt::Display) -> PkError {
    PkError::Failed(format!("{what}: {e}"))
}

/// A refused method call: polkit said no (dismissed or not allowed) →
/// Cancelled; anything else → Failed.
fn refused(e: zbus::Error) -> PkError {
    let text = e.to_string();
    if text.contains("NotAuthorized") || text.contains("RefusedByPolicy") {
        PkError::Cancelled
    } else {
        failed("PackageKit", text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal<B: serde::Serialize + zbus::zvariant::DynamicType>(member: &str, body: &B) -> Event {
        Event::Signal(
            Message::signal("/1", TX, member)
                .unwrap()
                .build(body)
                .unwrap(),
        )
    }

    fn run(events: Vec<Event>, alive: bool) -> (Result<(), PkError>, Vec<Step>) {
        let mut steps = Vec::new();
        let r = drive(events.into_iter(), || alive, |_, _| {}, &mut |s| {
            steps.push(s)
        });
        (r, steps)
    }

    /// PackageKit started while dnf was finishing answers "nothing" to
    /// everything; the store (always a Safyre app) knows that's wrong.
    #[test]
    fn empty_list_restarts_packagekit_and_asks_again() {
        let mut answers = vec![Ok(vec!["saf-store"]), Ok(vec![])];
        let mut restarts = 0;
        let r = with_retry(|| answers.pop().unwrap(), || restarts += 1);
        assert_eq!(r, Ok(vec!["saf-store"]));
        assert_eq!(restarts, 1);
    }

    #[test]
    fn a_full_list_is_not_asked_twice() {
        let mut asked = 0;
        let mut restarts = 0;
        let r = with_retry(
            || {
                asked += 1;
                Ok(vec!["saf3d"])
            },
            || restarts += 1,
        );
        assert_eq!((r, asked, restarts), (Ok(vec!["saf3d"]), 1, 0));
        // Still empty after the restart: empty it is.
        let r: Result<Vec<&str>, PkError> = with_retry(|| Ok(vec![]), || {});
        assert_eq!(r, Ok(vec![]));
    }

    #[test]
    fn finished_ok() {
        assert_eq!(
            run(vec![signal("Finished", &(EXIT_SUCCESS, 5u32))], true).0,
            Ok(())
        );
    }

    #[test]
    fn refused_is_cancelled() {
        let evs = vec![
            signal("ErrorCode", &(ERROR_NOT_AUTHORIZED, "no".to_string())),
            signal("Finished", &(2u32, 0u32)),
        ];
        assert_eq!(run(evs, true).0, Err(PkError::Cancelled));
    }

    #[test]
    fn other_error_fails() {
        let evs = vec![
            signal("ErrorCode", &(8u32, "not found".to_string())),
            signal("Finished", &(2u32, 0u32)),
        ];
        assert!(matches!(run(evs, true).0, Err(PkError::Failed(_))));
    }

    #[test]
    fn quiet_while_alive_keeps_waiting() {
        let evs = vec![
            Event::Quiet,
            Event::Quiet,
            signal("Finished", &(EXIT_SUCCESS, 0u32)),
        ];
        assert_eq!(run(evs, true).0, Ok(()));
    }

    /// PackageKit restarted mid-job: the row must not wait forever.
    #[test]
    fn quiet_and_gone_is_busy() {
        assert_eq!(run(vec![Event::Quiet], false).0, Err(PkError::Busy));
        assert_eq!(run(vec![Event::Gone], true).0, Err(PkError::Busy));
    }

    #[test]
    fn progress_becomes_steps() {
        let mut changed: HashMap<String, zbus::zvariant::Value> = HashMap::new();
        changed.insert("Percentage".into(), 40u32.into());
        let mut unknown: HashMap<String, zbus::zvariant::Value> = HashMap::new();
        unknown.insert("Percentage".into(), PERCENT_UNKNOWN.into());
        let evs = vec![
            signal("PropertiesChanged", &(TX, unknown, Vec::<String>::new())),
            signal("PropertiesChanged", &(TX, changed, Vec::<String>::new())),
            signal("Finished", &(EXIT_SUCCESS, 0u32)),
        ];
        let (r, steps) = run(evs, true);
        assert_eq!(r, Ok(()));
        assert_eq!(steps, [Step::Waiting, Step::Percent(40)]);
    }
}
