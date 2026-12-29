#!/usr/bin/env bash
# Installs what package.sh packed, as a user would: the installer, `tw`, and a plugin.
#   .github/test-install.sh TARGET
set -euo pipefail
cd "$(dirname "$0")/.."
target=$1
version=$(sed -n 's/^version = "\(.*\)"/\1/p' tuskwright/Cargo.toml | head -1)
work=$(mktemp -d)
.github/package.sh "$target" "$work/releases/v$version"

py=$(command -v python3 || command -v python)
"$py" -m http.server 8099 --bind 127.0.0.1 --directory "$work/releases" >/dev/null 2>&1 &
server=$!
trap 'kill $server; rm -rf "$work"' EXIT
sleep 2

export TUSKWRIGHT_RELEASES=http://127.0.0.1:8099 TUSKWRIGHT_VERSION=v$version TUSKWRIGHT_PG_TOOLS=0
export HOME=$work/home LOCALAPPDATA=$work/home XDG_DATA_HOME=$work/home
bin=$work/bin
exe=""
mkdir -p "$HOME" "$bin"
case "$target" in *windows*)
  exe=.exe
  LOCALAPPDATA=$(cygpath -w "$HOME") ;;
esac
installer() {
  if [ -n "$exe" ]; then
    TUSKWRIGHT_INSTALL=$(cygpath -w "$bin") powershell -NoProfile -ExecutionPolicy Bypass -File install.ps1
  else
    TUSKWRIGHT_INSTALL=$bin sh install.sh
  fi
}
fail() { echo "::error::$*"; exit 1; }
# has "what it is" "the text" "what has to be in it"
has() {
  case "$2" in *"$3"*) echo "ok: $1" ;; *) fail "$1: no '$3' in: $2" ;; esac
}

installer
has "the full name" "$("$bin/tuskwright$exe" --version)" "tuskwright $version"
has "the short name" "$("$bin/tw$exe" --version)" "tuskwright $version"

has "before" "$("$bin/tw$exe" list plugins | grep ^supabase)" "not installed"
"$bin/tw$exe" install plugin supabase aws-rds
has "after" "$("$bin/tuskwright$exe" list plugins | grep ^supabase)" "installed $version"
has "only those asked for" "$("$bin/tw$exe" list plugins | grep ^neon)" "not installed"
"$bin/tuskwright$exe" uninstall plugin supabase
has "removed" "$("$bin/tw$exe" list plugins | grep ^supabase)" "not installed"
has "the other stays" "$("$bin/tw$exe" list plugins | grep ^aws-rds)" "installed $version"

# Over itself; then with the short name gone, as after an upgrade from a version without it.
TUSKWRIGHT_FORCE=1 installer
has "installed again" "$("$bin/tw$exe" --version)" "tuskwright $version"
rm "$bin/tw$exe"
installer
has "the short name is back" "$("$bin/tw$exe" --version)" "tuskwright $version"

# Another program called tw stays.
rm "$bin/tw$exe"
if [ -n "$exe" ]; then cp /c/Windows/System32/whoami.exe "$bin/tw.exe"; else
  printf '#!/bin/sh\necho theirs\n' > "$bin/tw"
  chmod +x "$bin/tw"
fi
before=$(cksum < "$bin/tw$exe")
has "another tw is named" "$(installer)" "another program"
[ "$before" = "$(cksum < "$bin/tw$exe")" ] || fail "the installer replaced another program called tw"

# Macs: Apple silicon only, also from a terminal that runs under Rosetta and says x86_64.
if [ -z "$exe" ]; then
  mac=$work/mac
  mkdir -p "$mac"
  printf '#!/bin/sh\ncase "$1" in -s) echo Darwin ;; -m) echo x86_64 ;; esac\n' > "$mac/uname"
  printf '#!/bin/sh\necho "$ARM"\n' > "$mac/sysctl"
  chmod +x "$mac"/*
  on_mac() { PATH=$mac:$PATH TUSKWRIGHT_INSTALL=$work/macbin sh install.sh 2>&1 || true; }
  export TUSKWRIGHT_RELEASES=http://127.0.0.1:8099/none
  has "Intel Macs are told" "$(ARM=0 on_mac)" "Intel Macs are not supported"
  has "Rosetta gets the Apple silicon build" "$(ARM=1 on_mac)" "tuskwright-aarch64-apple-darwin.tar.gz"
fi
echo "all good"
