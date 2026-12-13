#!/usr/bin/env bash
# Does an app the user removed come back when the package that recommends
# it is upgraded? (Safyre's meniscus `Recommends` most Safyre apps.)
#
# Builds three tiny noarch packages — app-1, meta-1 and meta-2 (both
# `Recommends: app`) — installs meta-1 (pulls app in) into a throwaway
# install root, removes app, then upgrades to meta-2 with dnf5 (libsolv,
# the solver PackageKit's dnf5 backend uses). Prints STAYS REMOVED or
# CAME BACK. Needs rpmbuild, createrepo_c, dnf5, unshare; no real root.
set -euo pipefail

# The install root needs chroot: run as "root" in a private user namespace.
[ "$(id -u)" = 0 ] || exec unshare -r --map-auto bash "$0" "$@"

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

spec() { # name version [recommends]
  cat >"$tmp/$1-$2.spec" <<EOF
Name: $1
Version: $2
Release: 1
%global source_date_epoch_from_changelog 0
Summary: weak deps check $1
License: MIT
BuildArch: noarch
${3:+Recommends: $3}
%description
weak deps check
%files
EOF
  rpmbuild -bb --quiet --define "_topdir $tmp/build" --define "_rpmdir $4" "$tmp/$1-$2.spec"
}

mkdir -p "$tmp/r1" "$tmp/r2"
spec app 1 "" "$tmp/r1"
spec meta 1 app "$tmp/r1"
spec meta 2 app "$tmp/r2"
createrepo_c -q "$tmp/r1"
createrepo_c -q "$tmp/r2"

dnf() {
  dnf5 -y -q --installroot="$tmp/root" --releasever=45 --setopt=reposdir=/nonexistent \
    --setopt=install_weak_deps=True --setopt=cachedir="$tmp/cache" "$@" >/dev/null
}
dnf --repofrompath=r1,"$tmp/r1" --repo=r1 install meta
rpm --root "$tmp/root" -q app >/dev/null || { echo "SETUP FAILED: app not pulled in"; exit 2; }
dnf remove app
dnf --repofrompath=r1,"$tmp/r1" --repofrompath=r2,"$tmp/r2" --repo=r1 --repo=r2 upgrade
rpm --root "$tmp/root" -q meta | grep -q 'meta-2' || { echo "SETUP FAILED: meta not upgraded"; exit 2; }
if rpm --root "$tmp/root" -q app >/dev/null 2>&1; then echo "CAME BACK"; else echo "STAYS REMOVED"; fi
