//! `saf-store`: Saf Store. `--list` prints the Safyre apps PackageKit
//! offers, one per line, and exits.
//!
//! Built with the `fake` feature, `SAF_STORE_FAKE=1` shows eight made-up
//! apps and installs nothing, for trying the drop.

use saf_store::{
    app,
    pk::{DbusPk, Packages, PkError},
    single,
};

const USAGE: &str = "usage: saf-store [--list]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => window(),
        ["--list"] => list(),
        ["--version"] => println!("saf-store {}", env!("CARGO_PKG_VERSION")),
        ["-h" | "--help"] => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn packages() -> Result<Box<dyn Packages>, PkError> {
    #[cfg(feature = "fake")]
    if std::env::var_os("SAF_STORE_FAKE").is_some() {
        return Ok(Box::new(saf_store::pk::FakePk::demo()));
    }
    DbusPk::new().map(|pk| Box::new(pk) as Box<dyn Packages>)
}

fn window() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let claim = match runtime.as_deref().map(single::claim) {
        Some(Ok(Some(c))) => Some(c),
        Some(Ok(None)) => {
            // Another Saf Store is running: bring it forward instead.
            let sock = single::socket_path(runtime.as_deref().expect("runtime dir"));
            if single::forward_patiently(
                &sock,
                &single::Ask::Show,
                std::time::Duration::from_secs(3),
            ) {
                return;
            }
            None
        }
        Some(Err(e)) => {
            eprintln!("saf-store: not listening for a second start: {e}");
            None
        }
        None => None,
    };
    if let Err(e) = app::run(packages(), claim) {
        eprintln!("saf-store: {e:#}");
        std::process::exit(1);
    }
}

fn list() {
    let apps = DbusPk::new().and_then(|pk| pk.list());
    match apps {
        Ok(apps) => {
            for a in apps {
                let state = if a.installed {
                    "installed"
                } else {
                    "available"
                };
                println!(
                    "{}\t{state}\t{}: {}\t{}",
                    a.package, a.name, a.line, a.description
                );
            }
        }
        Err(e) => {
            eprintln!("saf-store: {e:?}");
            std::process::exit(1);
        }
    }
}
