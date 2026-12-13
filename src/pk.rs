//! The package system, behind [`Packages`]: [`DbusPk`] is PackageKit over
//! D-Bus; [`FakePk`] is a scripted stand-in for tests and for trying the
//! drop without touching packages.

mod dbus;

pub use dbus::DbusPk;

use crate::catalog::{App, PkgId};

/// The tag every Safyre app's package provides.
pub const TAG: &str = "safyre-app";

/// How far an install or removal has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Queued behind another job, or not saying how far yet.
    Waiting,
    Percent(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PkError {
    /// The password drop was dismissed, or the person may not do this.
    Cancelled,
    /// The package system couldn't be reached or is stuck.
    Busy,
    /// Anything else; the text is for the journal, not the screen.
    Failed(String),
}

pub trait Packages: Send + Sync {
    /// Every Safyre app, installed or not, with descriptions.
    fn list(&self) -> Result<Vec<App>, PkError>;
    fn online(&self) -> bool;
    fn install(&self, id: &PkgId, on: &mut dyn FnMut(Step)) -> Result<(), PkError>;
    fn remove(&self, id: &PkgId, on: &mut dyn FnMut(Step)) -> Result<(), PkError>;
}

#[cfg(any(test, feature = "fake"))]
pub use fake::FakePk;

#[cfg(any(test, feature = "fake"))]
mod fake {
    use std::{collections::VecDeque, sync::Mutex};

    use super::{Packages, PkError, Step};
    use crate::catalog::{App, ORIGIN, PkgId, merge};

    /// Scripted package system: `found` as PackageKit would answer, each
    /// job reports Waiting, 50 %, 100 % and then the next scripted result
    /// (Ok when none is left); a good job flips the package's installed state.
    pub struct FakePk {
        found: Mutex<Vec<(PkgId, String, bool)>>,
        online: bool,
        results: Mutex<VecDeque<Result<(), PkError>>>,
        calls: Mutex<Vec<String>>,
    }

    impl FakePk {
        pub fn new(found: Vec<(PkgId, String, bool)>) -> FakePk {
            FakePk {
                found: Mutex::new(found),
                online: true,
                results: Mutex::new(VecDeque::new()),
                calls: Mutex::new(Vec::new()),
            }
        }

        /// The eight Safyre apps, for trying the drop.
        pub fn demo() -> FakePk {
            let apps = [
                ("saf3d", "Saf3D: design 3D scenes", false),
                ("safnet", "SafNet: private web browser", true),
                (
                    "safyre-battery",
                    "Safyre Battery: see your charge as a water drop",
                    true,
                ),
                ("safyre-files", "Safyre Files: browse your files", true),
                (
                    "safyre-image",
                    "Safyre Image: edit pictures and photos",
                    false,
                ),
                (
                    "safyre-settings",
                    "Safyre Settings: change how Safyre looks and works",
                    true,
                ),
                ("safyre-terminal", "Safyre Terminal: type commands", true),
                (
                    "safyre-voice",
                    "Safyre Voice: change your voice live",
                    false,
                ),
            ];
            FakePk::new(
                apps.iter()
                    .map(|(name, summary, installed)| {
                        let data = if *installed {
                            format!("installed:{ORIGIN}")
                        } else {
                            ORIGIN.into()
                        };
                        let id =
                            PkgId::parse(&format!("{name};1-1;noarch;{data}")).expect("demo id");
                        (id, summary.to_string(), *installed)
                    })
                    .collect(),
            )
        }

        pub fn offline(mut self) -> FakePk {
            self.online = false;
            self
        }

        /// The result of the next job.
        pub fn then(&self, r: Result<(), PkError>) {
            self.results.lock().expect("fake").push_back(r);
        }

        /// The jobs asked for so far: `install <name>` / `remove <name>`.
        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().expect("fake").clone()
        }

        fn job(
            &self,
            what: &str,
            id: &PkgId,
            installed: bool,
            on: &mut dyn FnMut(Step),
        ) -> Result<(), PkError> {
            self.calls
                .lock()
                .expect("fake")
                .push(format!("{what} {}", id.name));
            for s in [Step::Waiting, Step::Percent(50), Step::Percent(100)] {
                on(s);
            }
            let r = self
                .results
                .lock()
                .expect("fake")
                .pop_front()
                .unwrap_or(Ok(()));
            if r.is_ok() {
                for f in self.found.lock().expect("fake").iter_mut() {
                    if f.0.name == id.name {
                        f.2 = installed;
                        f.0.data = if installed {
                            format!("installed:{ORIGIN}")
                        } else {
                            ORIGIN.into()
                        };
                    }
                }
            }
            r
        }
    }

    impl Packages for FakePk {
        fn list(&self) -> Result<Vec<App>, PkError> {
            let mut apps = merge(self.found.lock().expect("fake").clone());
            for a in &mut apps {
                a.description = format!("{}: {}.", a.name, a.line);
            }
            Ok(apps)
        }

        fn online(&self) -> bool {
            self.online
        }

        fn install(&self, id: &PkgId, on: &mut dyn FnMut(Step)) -> Result<(), PkError> {
            self.job("install", id, true, on)
        }

        fn remove(&self, id: &PkgId, on: &mut dyn FnMut(Step)) -> Result<(), PkError> {
            self.job("remove", id, false, on)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ORIGIN, PkgId};

    fn found(name: &str, summary: &str, installed: bool) -> (PkgId, String, bool) {
        let data = if installed {
            format!("installed:{ORIGIN}")
        } else {
            ORIGIN.into()
        };
        (
            PkgId::parse(&format!("{name};1-1;noarch;{data}")).unwrap(),
            summary.into(),
            installed,
        )
    }

    fn pk() -> FakePk {
        FakePk::new(vec![
            found("saf3d", "Saf3D: design 3D scenes", false),
            found("safnet", "SafNet: private web browser", true),
        ])
    }

    #[test]
    fn fake_lists_scripted_apps() {
        let apps = pk().list().unwrap();
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Saf3D", "SafNet"]);
        assert!(!apps[0].installed && apps[1].installed);
    }

    #[test]
    fn fake_reports_steps_then_ok() {
        let pk = pk();
        let id = pk.list().unwrap()[0].id.clone();
        let mut steps = Vec::new();
        assert_eq!(pk.install(&id, &mut |s| steps.push(s)), Ok(()));
        assert_eq!(
            steps,
            [Step::Waiting, Step::Percent(50), Step::Percent(100)]
        );
        assert!(pk.list().unwrap()[0].installed, "installed after");
        assert_eq!(pk.calls(), ["install saf3d"]);
    }

    #[test]
    fn fake_cancelled_install() {
        let pk = pk();
        pk.then(Err(PkError::Cancelled));
        let id = pk.list().unwrap()[0].id.clone();
        assert_eq!(pk.install(&id, &mut |_| {}), Err(PkError::Cancelled));
        assert!(!pk.list().unwrap()[0].installed);
        assert_eq!(pk.calls(), ["install saf3d"]);
    }

    #[test]
    fn fake_offline_and_remove() {
        let pk = pk().offline();
        assert!(!pk.online());
        let id = pk.list().unwrap()[1].id.clone();
        assert_eq!(pk.remove(&id, &mut |_| {}), Ok(()));
        assert!(!pk.list().unwrap()[1].installed);
    }
}
