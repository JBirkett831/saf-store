//! `saf-store`: Saf Store. `--list` prints the Safyre apps PackageKit
//! offers, one per line, and exits.

use saf_store::pk::{DbusPk, Packages as _};

const USAGE: &str = "usage: saf-store [--list]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--list"] => list(),
        ["--version"] => println!("saf-store {}", env!("CARGO_PKG_VERSION")),
        ["-h" | "--help"] => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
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
