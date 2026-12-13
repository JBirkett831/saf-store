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
    blocking::{Connection, MessageIterator, Proxy},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use super::{Packages, PkError, Step, TAG};
use crate::catalog::{App, PkgId, merge};

const SERVICE: &str = "org.freedesktop.PackageKit";
const ROOT: &str = "/org/freedesktop/PackageKit";
const TX: &str = "org.freedesktop.PackageKit.Transaction";

/// PkFilterEnum NONE = 1.
const FILTER_NONE: u64 = 1 << 1;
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
        mut on_signal: impl FnMut(&str, &Message),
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
        let messages =
            MessageIterator::for_match_rule(rule, &self.conn, None).map_err(|_| PkError::Busy)?;
        let tx = Proxy::new(&self.conn, SERVICE, path, TX).map_err(|_| PkError::Busy)?;
        let mut all = vec!["interactive=true", "locale=en_US.UTF-8", "background=false"];
        all.extend_from_slice(hints);
        tx.call_method("SetHints", &(all,))
            .map_err(|e| failed("SetHints", e))?;
        start(&tx).map_err(refused)?;

        let mut error = None;
        for msg in messages {
            let Ok(msg) = msg else {
                return Err(PkError::Busy);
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
                    let (_iface, changed, _gone): (
                        String,
                        HashMap<String, OwnedValue>,
                        Vec<String>,
                    ) = msg
                        .body()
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

impl Packages for DbusPk {
    fn list(&self) -> Result<Vec<App>, PkError> {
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
