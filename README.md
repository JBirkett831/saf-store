# Saf Store

Saf Store is Safyre OS's app store. It lists only Safyre-made apps (packages
that carry `Provides: safyre-app` in Safyre's COPR), lets you search them, and
installs, opens or removes each with one click through PackageKit.

```sh
cargo test --lib      # logic tests, no screen or packages needed
cargo run             # the drop (under meniscus)
cargo run -- --list   # print the apps PackageKit offers
```
