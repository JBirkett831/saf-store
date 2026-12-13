//! What the store shows and does, with no drawing: the apps, the search,
//! each row's state, and the jobs a click asks the worker for.

use std::collections::HashMap;

pub use crate::catalog::App;
use crate::{
    catalog::{PkgId, search},
    pk::{PkError, Step},
};

pub const TITLE: &str = "Saf Store";
pub const SEARCH_HINT: &str = "Search Safyre apps";
pub const NO_MATCH: &str = "No Safyre app matches that.";
pub const OFFLINE: &str = "Connect to the internet to install apps.";
pub const LOOKING: &str = "Looking for Safyre apps…";
pub const LIST_FAILED: &str = "Couldn't look for Safyre apps. Try again later.";
pub const INSTALL: &str = "Install";
pub const OPEN: &str = "Open";
pub const REMOVE: &str = "Remove";
pub const KEEP: &str = "Keep";

pub fn remove_question(name: &str) -> String {
    format!("Remove {name}? Your files stay.")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowState {
    Idle,
    Working {
        removing: bool,
        step: Step,
    },
    /// The line to show on the row.
    Failed(String),
    ConfirmRemove,
}

/// What a click or key asks for; each names its app's package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Install(String),
    Open(String),
    AskRemove(String),
    Remove(String),
    Keep(String),
    Toggle(String),
    /// The search text is now this.
    Type(String),
}

/// What the worker must do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    Install(PkgId),
    Remove(PkgId),
    Launch(String),
    Refresh,
}

pub struct Store {
    pub apps: Vec<App>,
    pub query: String,
    /// The row showing its description.
    pub open: Option<String>,
    pub rows: HashMap<String, RowState>,
    pub online: bool,
    pub loaded: bool,
    list_failed: bool,
    has_desktop: fn(&str) -> bool,
}

/// Whether the app has a launcher, `/usr/share/applications/<package>.desktop`.
pub fn desktop_file(package: &str) -> std::path::PathBuf {
    std::path::Path::new("/usr/share/applications").join(format!("{package}.desktop"))
}

impl Default for Store {
    fn default() -> Store {
        Store::new()
    }
}

impl Store {
    pub fn new() -> Store {
        Store::new_with(|p| desktop_file(p).exists())
    }

    pub fn new_with(has_desktop: fn(&str) -> bool) -> Store {
        Store {
            apps: Vec::new(),
            query: String::new(),
            open: None,
            rows: HashMap::new(),
            online: true,
            loaded: false,
            list_failed: false,
            has_desktop,
        }
    }

    fn app(&self, package: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.package == package)
    }

    fn working(&self, package: &str) -> bool {
        matches!(self.rows.get(package), Some(RowState::Working { .. }))
    }

    pub fn act(&mut self, a: Act) -> Option<Job> {
        match a {
            Act::Install(p) => {
                let app = self.app(&p)?;
                if !self.online || app.installed || self.working(&p) {
                    return None;
                }
                let id = app.id.clone();
                self.rows.insert(
                    p,
                    RowState::Working {
                        removing: false,
                        step: Step::Waiting,
                    },
                );
                Some(Job::Install(id))
            }
            Act::Open(p) => (self.button(&p) == Some(OPEN)).then_some(Job::Launch(p)),
            Act::AskRemove(p) => {
                if self.can_remove(&p) {
                    self.rows.insert(p, RowState::ConfirmRemove);
                }
                None
            }
            Act::Remove(p) => {
                if self.rows.get(&p) != Some(&RowState::ConfirmRemove) {
                    return None;
                }
                let id = self.app(&p)?.id.clone();
                self.rows.insert(
                    p,
                    RowState::Working {
                        removing: true,
                        step: Step::Waiting,
                    },
                );
                Some(Job::Remove(id))
            }
            Act::Keep(p) => {
                if self.rows.get(&p) == Some(&RowState::ConfirmRemove) {
                    self.rows.insert(p, RowState::Idle);
                }
                None
            }
            Act::Toggle(p) => {
                self.open = if self.open.as_deref() == Some(p.as_str()) {
                    None
                } else {
                    Some(p)
                };
                None
            }
            Act::Type(q) => {
                self.query = q;
                None
            }
        }
    }

    /// The apps the search lets through, by name.
    pub fn listed(&self) -> Vec<&App> {
        search(&self.apps, &self.query)
    }

    /// A fresh list (and whether the package system is online).
    pub fn on_list(&mut self, r: Result<(Vec<App>, bool), PkError>) {
        self.loaded = true;
        match r {
            Ok((apps, online)) => {
                let was: HashMap<String, bool> = self
                    .apps
                    .iter()
                    .map(|a| (a.package.clone(), a.installed))
                    .collect();
                self.apps = apps;
                // Rows the fresh list makes stale: a question about an app
                // that's gone, a failure the app has since got past.
                for (p, row) in self.rows.iter_mut() {
                    let now = self.apps.iter().find(|a| &a.package == p);
                    let stale = match row {
                        RowState::ConfirmRemove => {
                            !now.is_some_and(|a| a.installed && a.removable())
                        }
                        RowState::Failed(_) => now.map(|a| a.installed) != was.get(p).copied(),
                        _ => false,
                    };
                    if stale {
                        *row = RowState::Idle;
                    }
                }
                self.online = online;
                self.list_failed = false;
            }
            Err(_) => self.list_failed = true,
        }
    }

    pub fn on_step(&mut self, package: &str, s: Step) {
        if let Some(RowState::Working { step, .. }) = self.rows.get_mut(package) {
            *step = s;
        }
    }

    /// A job ended: the row's new state, and a refresh unless nothing changed.
    pub fn on_done(&mut self, package: &str, r: Result<(), PkError>) -> Option<Job> {
        let Some(RowState::Working { removing, .. }) = self.rows.get(package).cloned() else {
            return None;
        };
        let name = self
            .app(package)
            .map(|a| a.name.clone())
            .unwrap_or(package.into());
        match r {
            Ok(()) => {
                if let Some(a) = self.apps.iter_mut().find(|a| a.package == package) {
                    a.installed = !removing;
                }
                self.rows.insert(package.into(), RowState::Idle);
                Some(Job::Refresh)
            }
            Err(PkError::Cancelled) => {
                self.rows.insert(package.into(), RowState::Idle);
                None
            }
            Err(_) => {
                let verb = if removing { "remove" } else { "install" };
                self.rows.insert(
                    package.into(),
                    RowState::Failed(format!("Couldn't {verb} {name}. Try again.")),
                );
                Some(Job::Refresh)
            }
        }
    }

    /// The row's button: Install, Open (when it has a launcher), or none
    /// while it works.
    pub fn button(&self, package: &str) -> Option<&'static str> {
        let app = self.app(package)?;
        if self.working(package) {
            None
        } else if !app.installed {
            Some(INSTALL)
        } else if (self.has_desktop)(package) {
            Some(OPEN)
        } else {
            None
        }
    }

    pub fn can_remove(&self, package: &str) -> bool {
        self.app(package)
            .is_some_and(|a| a.installed && a.removable() && !self.working(package))
    }

    /// The one line under the search: looking, couldn't look, no match, or offline.
    pub fn message(&self) -> Option<String> {
        if !self.loaded {
            Some(LOOKING.into())
        } else if self.list_failed {
            Some(LIST_FAILED.into())
        } else if !self.query.trim().is_empty() && self.listed().is_empty() {
            Some(NO_MATCH.into())
        } else if !self.online {
            Some(OFFLINE.into())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ORIGIN, PkgId, merge};

    fn apps() -> Vec<App> {
        let f = |name: &str, summary: &str, installed: bool| {
            let data = if installed {
                format!("installed:{ORIGIN}")
            } else {
                ORIGIN.into()
            };
            (
                PkgId::parse(&format!("{name};1-1;noarch;{data}")).unwrap(),
                summary.to_string(),
                installed,
            )
        };
        let mut apps = merge(vec![
            f("saf3d", "Saf3D: design 3D scenes", true),
            f(
                "safyre-voice",
                "Safyre Voice: change your voice live",
                false,
            ),
            f("safyre-files", "Safyre Files: browse your files", true),
            f("safyre-battery", "Safyre Battery: see your charge", true),
        ]);
        apps[0].description = "Build scenes with sky and water.".into();
        apps
    }

    /// A loaded store; every app but safyre-battery has a .desktop file.
    fn store() -> Store {
        let mut s = Store::new_with(|p| p != "safyre-battery");
        s.on_list(Ok((apps(), true)));
        s
    }

    fn voice_id(s: &Store) -> PkgId {
        s.apps
            .iter()
            .find(|a| a.package == "safyre-voice")
            .unwrap()
            .id
            .clone()
    }

    #[test]
    fn install_shows_progress_then_open() {
        let mut s = store();
        assert_eq!(s.button("safyre-voice"), Some(INSTALL));
        let id = voice_id(&s);
        assert_eq!(
            s.act(Act::Install("safyre-voice".into())),
            Some(Job::Install(id))
        );
        assert_eq!(s.button("safyre-voice"), None, "no button while working");
        s.on_step("safyre-voice", Step::Percent(40));
        assert_eq!(
            s.rows["safyre-voice"],
            RowState::Working {
                removing: false,
                step: Step::Percent(40)
            }
        );
        assert_eq!(s.on_done("safyre-voice", Ok(())), Some(Job::Refresh));
        assert_eq!(s.button("safyre-voice"), Some(OPEN));
        assert_eq!(
            s.act(Act::Open("safyre-voice".into())),
            Some(Job::Launch("safyre-voice".into()))
        );
    }

    #[test]
    fn cancelled_install_is_quiet() {
        let mut s = store();
        s.act(Act::Install("safyre-voice".into()));
        assert_eq!(s.on_done("safyre-voice", Err(PkError::Cancelled)), None);
        assert_eq!(s.rows.get("safyre-voice"), Some(&RowState::Idle));
        assert_eq!(s.button("safyre-voice"), Some(INSTALL));
        assert_eq!(s.message(), None);
    }

    #[test]
    fn failed_install_says_try_again() {
        let mut s = store();
        s.act(Act::Install("safyre-voice".into()));
        s.on_done("safyre-voice", Err(PkError::Failed("x".into())));
        assert_eq!(
            s.rows["safyre-voice"],
            RowState::Failed("Couldn't install Safyre Voice. Try again.".into())
        );
        assert_eq!(s.button("safyre-voice"), Some(INSTALL));
        // Trying again clears it.
        assert!(s.act(Act::Install("safyre-voice".into())).is_some());
        assert!(matches!(s.rows["safyre-voice"], RowState::Working { .. }));
    }

    #[test]
    fn offline_disables_install_and_says_so() {
        let mut s = Store::new_with(|_| true);
        s.on_list(Ok((apps(), false)));
        assert_eq!(s.act(Act::Install("safyre-voice".into())), None);
        assert_eq!(s.message().as_deref(), Some(OFFLINE));
        // Open still works offline.
        assert!(s.act(Act::Open("saf3d".into())).is_some());
    }

    #[test]
    fn remove_asks_first_and_keep_backs_out() {
        let mut s = store();
        assert_eq!(
            s.act(Act::Remove("saf3d".into())),
            None,
            "not without asking"
        );
        assert_eq!(s.act(Act::AskRemove("saf3d".into())), None);
        assert_eq!(s.rows["saf3d"], RowState::ConfirmRemove);
        assert_eq!(remove_question("Saf3D"), "Remove Saf3D? Your files stay.");
        assert_eq!(s.act(Act::Keep("saf3d".into())), None);
        assert_eq!(s.rows["saf3d"], RowState::Idle);
        s.act(Act::AskRemove("saf3d".into()));
        let id = s
            .apps
            .iter()
            .find(|a| a.package == "saf3d")
            .unwrap()
            .id
            .clone();
        assert_eq!(s.act(Act::Remove("saf3d".into())), Some(Job::Remove(id)));
        assert_eq!(
            s.rows["saf3d"],
            RowState::Working {
                removing: true,
                step: Step::Waiting
            }
        );
        s.on_done("saf3d", Ok(()));
        assert_eq!(s.button("saf3d"), Some(INSTALL));
        s.act(Act::AskRemove("safyre-battery".into()));
        s.act(Act::Remove("safyre-battery".into()));
        s.on_done("safyre-battery", Err(PkError::Busy));
        assert_eq!(
            s.rows["safyre-battery"],
            RowState::Failed("Couldn't remove Safyre Battery. Try again.".into())
        );
    }

    #[test]
    fn protected_apps_have_no_remove() {
        let mut s = store();
        assert!(!s.can_remove("safyre-files"));
        assert_eq!(s.act(Act::AskRemove("safyre-files".into())), None);
        assert_ne!(s.rows.get("safyre-files"), Some(&RowState::ConfirmRemove));
        assert!(s.can_remove("saf3d"));
        assert!(!s.can_remove("safyre-voice"), "not installed");
    }

    #[test]
    fn search_narrows_and_no_match_message() {
        let mut s = store();
        s.act(Act::Type("VOICE".into()));
        let names: Vec<_> = s.listed().iter().map(|a| a.package.clone()).collect();
        assert_eq!(names, ["safyre-voice"]);
        s.act(Act::Type("sky".into()));
        assert_eq!(s.listed().len(), 1, "matches the description");
        s.act(Act::Type("zzz".into()));
        assert!(s.listed().is_empty());
        assert_eq!(s.message().as_deref(), Some(NO_MATCH));
        s.act(Act::Type(String::new()));
        assert_eq!(s.listed().len(), 4);
        assert_eq!(s.message(), None);
    }

    #[test]
    fn toggle_opens_one_row_at_a_time() {
        let mut s = store();
        s.act(Act::Toggle("saf3d".into()));
        assert_eq!(s.open.as_deref(), Some("saf3d"));
        s.act(Act::Toggle("safyre-voice".into()));
        assert_eq!(s.open.as_deref(), Some("safyre-voice"));
        s.act(Act::Toggle("safyre-voice".into()));
        assert_eq!(s.open, None);
    }

    #[test]
    fn open_hidden_without_desktop_file() {
        let mut s = store();
        assert_eq!(s.button("safyre-battery"), None);
        assert_eq!(s.act(Act::Open("safyre-battery".into())), None);
        assert!(s.can_remove("safyre-battery"), "can still be removed");
    }

    #[test]
    fn busy_package_system_waits_not_errors() {
        let mut s = store();
        s.act(Act::Install("safyre-voice".into()));
        s.on_step("safyre-voice", Step::Waiting);
        assert_eq!(
            s.rows["safyre-voice"],
            RowState::Working {
                removing: false,
                step: Step::Waiting
            }
        );
        assert_eq!(s.message(), None);
        // A second click while it waits does nothing.
        assert_eq!(s.act(Act::Install("safyre-voice".into())), None);
    }

    #[test]
    fn refresh_updates_buttons_after_outside_change() {
        let mut s = store();
        let mut gone = apps();
        for a in &mut gone {
            if a.package == "saf3d" {
                a.installed = false;
            }
        }
        s.on_list(Ok((gone, true)));
        assert_eq!(s.button("saf3d"), Some(INSTALL));
        assert!(!s.can_remove("saf3d"));
    }

    /// Removed in a terminal while the store asked "Remove X?": the
    /// question goes; installed elsewhere after a failure: the line goes.
    #[test]
    fn refresh_clears_stale_questions_and_failures() {
        let mut s = store();
        s.act(Act::AskRemove("saf3d".into()));
        s.act(Act::Install("safyre-voice".into()));
        s.on_done("safyre-voice", Err(PkError::Failed("x".into())));
        let mut changed = apps();
        for a in &mut changed {
            a.installed = a.package != "saf3d";
        }
        s.on_list(Ok((changed, true)));
        assert_eq!(s.rows.get("saf3d"), Some(&RowState::Idle));
        assert_eq!(s.rows.get("safyre-voice"), Some(&RowState::Idle));
        assert_eq!(s.button("saf3d"), Some(INSTALL));
    }

    #[test]
    fn refresh_keeps_a_job_in_flight() {
        let mut s = store();
        s.act(Act::Install("safyre-voice".into()));
        s.on_list(Ok((apps(), true)));
        assert!(matches!(s.rows["safyre-voice"], RowState::Working { .. }));
    }

    #[test]
    fn odd_summary_and_duplicates_list_once() {
        let id = |data: &str| PkgId::parse(&format!("odd;1-1;aarch64;{data}")).unwrap();
        let apps = merge(vec![
            (id(ORIGIN), "A thing without a name".into(), false),
            (
                id(&format!("installed:{ORIGIN}")),
                "A thing without a name".into(),
                true,
            ),
        ]);
        let mut s = Store::new_with(|_| false);
        s.on_list(Ok((apps, true)));
        assert_eq!(s.listed().len(), 1);
        assert_eq!(s.listed()[0].name, "odd");
        assert_eq!(s.listed()[0].line, "A thing without a name");
    }

    #[test]
    fn before_and_after_a_failed_list() {
        let mut s = Store::new_with(|_| true);
        assert!(!s.loaded);
        assert_eq!(s.message().as_deref(), Some(LOOKING));
        s.on_list(Err(PkError::Busy));
        assert!(s.loaded);
        assert_eq!(s.message().as_deref(), Some(LIST_FAILED));
    }
}
