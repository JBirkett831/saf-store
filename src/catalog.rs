//! The app list: Safyre apps out of what PackageKit says provides the
//! `safyre-app` tag, one per package, with a display name and one-liner
//! from the package summary, and search over them.

/// Safyre's own repository (the COPR), as PackageKit names a package's origin.
pub const ORIGIN: &str = "copr:copr.fedorainfracloud.org:safyre:safyre";

/// Apps Saf Store won't remove: without them there's no way back.
pub const PROTECTED: [&str; 3] = ["safyre-settings", "safyre-files", "saf-store"];

/// A PackageKit package id, `name;version;arch;data`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkgId {
    pub name: String,
    pub version: String,
    pub arch: String,
    /// The repository, `installed:<repo>` once installed.
    pub data: String,
}

impl PkgId {
    pub fn parse(id: &str) -> Option<PkgId> {
        let mut parts = id.split(';');
        let (name, version, arch, data) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || name.is_empty() || version.is_empty() || arch.is_empty() {
            return None;
        }
        Some(PkgId {
            name: name.into(),
            version: version.into(),
            arch: arch.into(),
            data: data.into(),
        })
    }

    pub fn to_id(&self) -> String {
        format!("{};{};{};{}", self.name, self.version, self.arch, self.data)
    }
}

/// Whether a package came (or comes) from Safyre's repository.
pub fn is_safyre(data: &str) -> bool {
    data.strip_prefix("installed:").unwrap_or(data) == ORIGIN
}

/// `"Saf3D: design 3D scenes"` → ("Saf3D", "design 3D scenes"); a summary
/// not in that form → (package name, whole summary).
pub fn split_summary(summary: &str, package: &str) -> (String, String) {
    match summary.split_once(": ") {
        Some((name, line)) if !name.trim().is_empty() => (name.trim().into(), line.trim().into()),
        _ => (package.into(), summary.trim().into()),
    }
}

/// One Safyre app as the store shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub package: String,
    pub name: String,
    pub line: String,
    pub description: String,
    pub installed: bool,
    pub id: PkgId,
}

impl App {
    pub fn removable(&self) -> bool {
        !PROTECTED.contains(&self.package.as_str())
    }
}

/// The apps among PackageKit's (id, summary, installed) answers: Safyre's
/// repository only, no source packages, one per package (the installed
/// one if any, else the newest offered), sorted by name.
pub fn merge(found: Vec<(PkgId, String, bool)>) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for (id, summary, installed) in found {
        if !is_safyre(&id.data) || id.arch == "src" {
            continue;
        }
        let (name, line) = split_summary(&summary, &id.name);
        let app = App {
            package: id.name.clone(),
            name,
            line,
            description: String::new(),
            installed,
            id,
        };
        match apps.iter_mut().find(|a| a.package == app.package) {
            Some(old) if app.installed && !old.installed => *old = app,
            Some(old)
                if app.installed == old.installed
                    && rpm_cmp(&app.id.version, &old.id.version).is_gt() =>
            {
                *old = app
            }
            Some(_) => {}
            None => apps.push(app),
        }
    }
    apps.sort_by_key(|a| (a.name.to_lowercase(), a.package.clone()));
    apps
}

/// Marks the apps among `installed` (PackageKit's installed packages, by
/// name, wherever they were installed from) as installed, with that
/// package's id for removing it.
pub fn mark_installed(apps: &mut [App], installed: &[PkgId]) {
    for a in apps {
        if let Some(id) = installed
            .iter()
            .find(|i| i.name == a.package && i.arch != "src")
        {
            a.installed = true;
            a.id = id.clone();
        }
    }
}

/// Compares two package versions (`[epoch:]version-release`) the way rpm
/// does: digit runs as numbers, letter runs as text, a digit run beats a
/// letter run, separators only separate.
pub fn rpm_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |v: &str| match v.split_once(':') {
        Some((e, rest)) if e.chars().all(|c| c.is_ascii_digit()) => {
            (e.parse::<u64>().unwrap_or(0), rest.to_string())
        }
        _ => (0, v.to_string()),
    };
    let ((ea, a), (eb, b)) = (split(a), split(b));
    let vr = |s: &str| -> (String, String) {
        match s.rsplit_once('-') {
            Some((v, r)) => (v.into(), r.into()),
            None => (s.into(), String::new()),
        }
    };
    let ((va, ra), (vb, rb)) = (vr(&a), vr(&b));
    ea.cmp(&eb)
        .then_with(|| vercmp(&va, &vb))
        .then_with(|| vercmp(&ra, &rb))
}

/// rpm's rpmvercmp on one part (a version or a release).
fn vercmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        let skip =
            |s: &[u8]| -> usize { s.iter().take_while(|c| !c.is_ascii_alphanumeric()).count() };
        a = &a[skip(a)..];
        b = &b[skip(b)..];
        if a.is_empty() || b.is_empty() {
            break;
        }
        let num = a[0].is_ascii_digit();
        let run = |s: &[u8]| -> usize {
            s.iter()
                .take_while(|c| {
                    if num {
                        c.is_ascii_digit()
                    } else {
                        c.is_ascii_alphabetic()
                    }
                })
                .count()
        };
        let (ra, rb) = (run(a), run(b));
        if rb == 0 {
            return if num { Greater } else { Less };
        }
        let (sa, sb) = (&a[..ra], &b[..rb]);
        let ord = if num {
            let trim =
                |s: &[u8]| -> Vec<u8> { s.iter().skip_while(|c| **c == b'0').copied().collect() };
            let (ta, tb) = (trim(sa), trim(sb));
            ta.len().cmp(&tb.len()).then(ta.cmp(&tb))
        } else {
            sa.cmp(sb)
        };
        if ord != Equal {
            return ord;
        }
        a = &a[ra..];
        b = &b[rb..];
    }
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Equal,
        (true, false) => Less,
        _ => Greater,
    }
}

/// The apps whose name, one-liner or description contains `q` (any case);
/// all of them for an empty `q`.
pub fn search<'a>(apps: &'a [App], q: &str) -> Vec<&'a App> {
    let q = q.trim().to_lowercase();
    apps.iter()
        .filter(|a| {
            q.is_empty()
                || [&a.name, &a.line, &a.description]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&q))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAF: &str = "copr:copr.fedorainfracloud.org:safyre:safyre";

    fn id(name: &str, version: &str, arch: &str, data: &str) -> PkgId {
        PkgId::parse(&format!("{name};{version};{arch};{data}")).unwrap()
    }

    fn app(package: &str, name: &str, line: &str, description: &str) -> App {
        App {
            package: package.into(),
            name: name.into(),
            line: line.into(),
            description: description.into(),
            installed: false,
            id: id(package, "1-1", "noarch", SAF),
        }
    }

    #[test]
    fn parses_package_ids() {
        let p = PkgId::parse(
            "saf3d;0.6.0-0.2.fc45;aarch64;installed:copr:copr.fedorainfracloud.org:safyre:safyre",
        )
        .unwrap();
        assert_eq!((p.name.as_str(), p.arch.as_str()), ("saf3d", "aarch64"));
        assert_eq!(p.version, "0.6.0-0.2.fc45");
        assert!(is_safyre(&p.data));
        assert_eq!(
            p.to_id(),
            "saf3d;0.6.0-0.2.fc45;aarch64;installed:copr:copr.fedorainfracloud.org:safyre:safyre"
        );
        assert!(PkgId::parse("broken").is_none());
        assert!(PkgId::parse(";1;noarch;x").is_none());
    }

    #[test]
    fn only_safyre_origin() {
        assert!(is_safyre(ORIGIN));
        assert!(is_safyre(&format!("installed:{ORIGIN}")));
        assert!(!is_safyre("fedora"));
        assert!(!is_safyre("installed:fedora"));
        assert!(!is_safyre("copr:copr.fedorainfracloud.org:someone:safyre"));
        assert!(!is_safyre("installed"));
    }

    #[test]
    fn splits_summaries() {
        assert_eq!(
            split_summary("Saf3D: design 3D scenes", "saf3d"),
            ("Saf3D".into(), "design 3D scenes".into())
        );
        assert_eq!(
            split_summary("Safyre's drop 3D designer", "saf3d"),
            ("saf3d".into(), "Safyre's drop 3D designer".into())
        );
        assert_eq!(
            split_summary("SafNet: a: b", "safnet"),
            ("SafNet".into(), "a: b".into())
        );
    }

    #[test]
    fn merge_dedupes_filters_sorts() {
        let found = vec![
            (
                id("safnet", "0.8-1", "aarch64", SAF),
                "SafNet: private web browser".into(),
                false,
            ),
            (
                id("saf3d", "0.6.0-0.2", "aarch64", SAF),
                "Saf3D: design 3D scenes".into(),
                false,
            ),
            (
                id("saf3d", "0.6.0-0.1", "aarch64", &format!("installed:{SAF}")),
                "Saf3D: design 3D scenes".into(),
                true,
            ),
            (
                id("saf3d", "0.6.0-0.2", "src", SAF),
                "Saf3D: design 3D scenes".into(),
                false,
            ),
            (
                id("evil", "1-1", "noarch", "fedora"),
                "Evil: not ours".into(),
                false,
            ),
        ];
        let apps = merge(found);
        let names: Vec<_> = apps.iter().map(|a| a.package.as_str()).collect();
        assert_eq!(names, ["saf3d", "safnet"]); // "Saf3D" < "SafNet"
        assert!(apps[0].installed);
        assert_eq!(apps[0].id.version, "0.6.0-0.1");
        assert_eq!(apps[0].name, "Saf3D");
        assert_eq!(apps[1].line, "private web browser");
        assert!(apps.iter().all(|a| a.description.is_empty()));
    }

    #[test]
    fn newest_available_build_wins() {
        let found = vec![
            (
                id("saf3d", "0.6.0-0.9.fc45", "aarch64", SAF),
                "Saf3D: old".into(),
                false,
            ),
            (
                id("saf3d", "0.6.0-0.10.fc45", "aarch64", SAF),
                "Saf3D: new".into(),
                false,
            ),
            (
                id("saf3d", "0.6.0-0.2.fc45", "aarch64", SAF),
                "Saf3D: older".into(),
                false,
            ),
        ];
        let apps = merge(found);
        assert_eq!(apps[0].id.version, "0.6.0-0.10.fc45");
        assert_eq!(apps[0].line, "new");
    }

    #[test]
    fn rpm_versions_compare_like_rpm() {
        use std::cmp::Ordering::*;
        assert_eq!(rpm_cmp("0.6.0-0.10.fc45", "0.6.0-0.9.fc45"), Greater);
        assert_eq!(rpm_cmp("1.0-1", "1.0-1"), Equal);
        assert_eq!(rpm_cmp("1.0a-1", "1.0-1"), Greater);
        assert_eq!(rpm_cmp("2.0-1", "10.0-1"), Less);
        assert_eq!(
            rpm_cmp("1.0-0.1.20261212git66bb788", "1.0-0.1.20261210git9a9ae03"),
            Greater
        );
    }

    /// An app installed from another copy of Safyre's repo (the ISO's
    /// local repo) or before it carried the tag is still installed.
    #[test]
    fn installed_by_name_whatever_its_origin() {
        let mut apps = merge(vec![(
            id("safyre-settings", "0.1.0-0.10", "aarch64", SAF),
            "Safyre Settings: change things".into(),
            false,
        )]);
        let installed = id(
            "safyre-settings",
            "0.1.0-0.9",
            "aarch64",
            "installed:safyre-local",
        );
        mark_installed(&mut apps, std::slice::from_ref(&installed));
        assert!(apps[0].installed);
        assert_eq!(apps[0].id, installed, "Remove takes the installed one");
        // Not installed stays so.
        let mut apps2 = merge(vec![(
            id("saf3d", "1-1", "noarch", SAF),
            "Saf3D: x".into(),
            false,
        )]);
        mark_installed(&mut apps2, &[installed]);
        assert!(!apps2[0].installed);
    }

    #[test]
    fn protected_apps_not_removable() {
        for p in ["safyre-settings", "safyre-files", "saf-store"] {
            assert!(!app(p, p, "", "").removable(), "{p}");
        }
        assert!(app("saf3d", "Saf3D", "", "").removable());
    }

    #[test]
    fn search_matches_name_line_description_case_insensitive() {
        let apps = vec![
            app(
                "safyre-image",
                "Safyre Image",
                "edit pictures",
                "Edit photos and drawings.",
            ),
            app(
                "safnet",
                "SafNet",
                "private web browser",
                "Browse privately.",
            ),
        ];
        let hits: Vec<_> = search(&apps, "PHOTO")
            .iter()
            .map(|a| a.package.clone())
            .collect();
        assert_eq!(hits, ["safyre-image"]);
        assert_eq!(search(&apps, "  web ").len(), 1);
        assert_eq!(search(&apps, "safnet").len(), 1);
        assert_eq!(search(&apps, "  ").len(), 2);
        assert!(search(&apps, "zzz").is_empty());
    }
}
