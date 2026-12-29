#!/bin/sh
# Installs or upgrades the tuskwright CLI (with the web UI: `tuskwright serve`) from GitHub releases.
#   curl -fsSL https://raw.githubusercontent.com/codejunction/tuskwright/main/install.sh | sh
# Run it again to upgrade. Variables:
#   TUSKWRIGHT_VERSION=v0.1.1  install that release instead of the latest
#   TUSKWRIGHT_INSTALL=DIR     install into DIR (default: where tuskwright already is, else ~/.local/bin)
#   TUSKWRIGHT_PG_TOOLS=1|0    download the PostgreSQL client tools when pg_dump is missing, or not (default: ask)
#   TUSKWRIGHT_FORCE=1         reinstall when that version is already installed
#   TUSKWRIGHT_RELEASES=URL    download from URL/<version>/ instead of GitHub (a mirror)
set -eu

repo=codejunction/tuskwright

case "$(uname -s)" in
  Linux) os=unknown-linux-gnu ;;
  Darwin) os=apple-darwin ;;
  *) echo "tuskwright: unsupported system $(uname -s); on Windows use install.ps1" >&2; exit 1 ;;
esac
case "$(uname -m)" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) echo "tuskwright: unsupported CPU $(uname -m)" >&2; exit 1 ;;
esac
if [ "$os-$arch" = apple-darwin-x86_64 ]; then
  # A terminal under Rosetta says x86_64 on Apple silicon too.
  if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
    arch=aarch64
  else
    echo "tuskwright: Intel Macs are not supported, only Macs with Apple silicon (M1 or later)." >&2
    exit 1
  fi
fi

# Upgrade in place: the folder of the tuskwright on PATH, when it is writable.
existing=$(command -v tuskwright 2>/dev/null || true)
if [ -n "${TUSKWRIGHT_INSTALL:-}" ]; then
  bin_dir=$TUSKWRIGHT_INSTALL
elif [ -n "$existing" ] && [ -w "$(dirname "$existing")" ]; then
  bin_dir=$(dirname "$existing")
else
  bin_dir=$HOME/.local/bin
fi
tw=$bin_dir/tuskwright
current=""
if [ -x "$tw" ]; then
  current=$("$tw" --version 2>/dev/null | awk '{print $2}') || current=""
fi

if [ -n "${TUSKWRIGHT_VERSION:-}" ]; then
  tag=$TUSKWRIGHT_VERSION
else
  # .../releases/latest redirects to .../releases/tag/<tag>
  tag=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest" | sed 's#.*/tag/##')
fi
case "$tag" in
  v*) ;;
  *) echo "tuskwright: cannot find a release. Releases: https://github.com/$repo/releases" >&2; exit 1 ;;
esac
want=${tag#v}

if [ "$current" = "$want" ] && [ "${TUSKWRIGHT_FORCE:-0}" != 1 ]; then
  echo "tuskwright $want is already installed in $bin_dir (TUSKWRIGHT_FORCE=1 reinstalls it)."
else
  if [ -n "$current" ]; then
    echo "Upgrading tuskwright $current to $want in $bin_dir"
  else
    echo "Installing tuskwright $want into $bin_dir"
  fi
  asset=tuskwright-$arch-$os.tar.gz
  url=${TUSKWRIGHT_RELEASES:-https://github.com/$repo/releases/download}/$tag/$asset
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL "$url" -o "$tmp/$asset" || {
    echo "tuskwright: no download at $url. Releases: https://github.com/$repo/releases" >&2
    exit 1
  }
  curl -fsSL "$url.sha256" -o "$tmp/$asset.sha256"
  want_sum=$(cut -d ' ' -f 1 "$tmp/$asset.sha256")
  if command -v sha256sum >/dev/null 2>&1; then
    got_sum=$(sha256sum "$tmp/$asset" | cut -d ' ' -f 1)
  else
    got_sum=$(shasum -a 256 "$tmp/$asset" | cut -d ' ' -f 1)
  fi
  if [ "$want_sum" != "$got_sum" ]; then
    echo "tuskwright: checksum mismatch for $asset" >&2
    exit 1
  fi
  tar -xzf "$tmp/$asset" -C "$tmp"
  mkdir -p "$bin_dir"
  # A new file, then a rename: a running tuskwright keeps its old copy.
  cp "$tmp/tuskwright" "$tw.new"
  chmod +x "$tw.new"
  mv -f "$tw.new" "$tw"
  echo "Installed $("$tw" --version 2>/dev/null || echo tuskwright) to $tw"
fi

# `tw`, the short name: a link next to it, unless that is another program's name.
short=$bin_dir/tw
serve="'tuskwright serve'"
ours() { [ "$(basename "$(readlink "$1" 2>/dev/null)" 2>/dev/null)" = tuskwright ]; }
taken=$(command -v tw 2>/dev/null || true)
if [ -e "$short" ]; then taken=$short; fi
if [ -n "$taken" ] && ! ours "$taken"; then
  echo "Note: 'tw' is another program here ($taken), so use 'tuskwright'."
else
  ln -sf tuskwright "$short"
  serve="'tuskwright serve' (or 'tw serve')"
fi

case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *) echo "Add $bin_dir to your PATH, e.g.: echo 'export PATH=\"$bin_dir:\$PATH\"' >> ~/.profile" ;;
esac

# Reading live databases needs pg_dump: offer Tuskwright's own copy of the client tools.
if ! "$tw" pg-tools >/dev/null 2>&1; then
  choice=${TUSKWRIGHT_PG_TOOLS:-}
  if [ -z "$choice" ]; then
    choice=0
    if { : </dev/tty; } 2>/dev/null; then
      printf "Reading live databases needs pg_dump, which is not installed.\nDownload the PostgreSQL client tools (pg_dump, psql, pg_restore; 40-90 MB) for Tuskwright? [Y/n] "
      read -r answer </dev/tty || answer=n
      case "$answer" in [nN]*) ;; *) choice=1 ;; esac
    fi
  fi
  if [ "$choice" = 1 ]; then
    "$tw" pg-tools --install
  else
    echo "Note: reading live databases needs pg_dump. Install the PostgreSQL client tools, or run 'tuskwright pg-tools --install'."
  fi
fi
echo "Run $serve to open the UI in your browser."
