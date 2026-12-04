#!/bin/sh
# Installs the tuskwright CLI (with the web UI: `tuskwright serve`) from the latest GitHub release.
#   curl -fsSL https://raw.githubusercontent.com/codejunction/tuskwright/main/install.sh | sh
# TUSKWRIGHT_VERSION=v0.1.0 picks a release; TUSKWRIGHT_INSTALL=/usr/local/bin picks the folder.
set -eu

repo=codejunction/tuskwright
bin_dir=${TUSKWRIGHT_INSTALL:-$HOME/.local/bin}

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

asset=tuskwright-$arch-$os.tar.gz
if [ -n "${TUSKWRIGHT_VERSION:-}" ]; then
  url=https://github.com/$repo/releases/download/$TUSKWRIGHT_VERSION/$asset
else
  url=https://github.com/$repo/releases/latest/download/$asset
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "Downloading $url"
curl -fsSL "$url" -o "$tmp/$asset" || {
  echo "tuskwright: no download at $url. Releases: https://github.com/$repo/releases" >&2
  exit 1
}
curl -fsSL "$url.sha256" -o "$tmp/$asset.sha256"

want=$(cut -d ' ' -f 1 "$tmp/$asset.sha256")
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$tmp/$asset" | cut -d ' ' -f 1)
else
  got=$(shasum -a 256 "$tmp/$asset" | cut -d ' ' -f 1)
fi
if [ "$want" != "$got" ]; then
  echo "tuskwright: checksum mismatch for $asset" >&2
  exit 1
fi

tar -xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$bin_dir"
mv "$tmp/tuskwright" "$bin_dir/tuskwright"
chmod +x "$bin_dir/tuskwright"
echo "Installed $("$bin_dir/tuskwright" --version 2>/dev/null || echo tuskwright) to $bin_dir/tuskwright"

case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *) echo "Add $bin_dir to your PATH, e.g.: echo 'export PATH=\"$bin_dir:\$PATH\"' >> ~/.profile" ;;
esac
command -v pg_dump >/dev/null 2>&1 ||
  echo "Note: reading live databases needs pg_dump (the PostgreSQL client tools) on PATH."
echo "Run 'tuskwright serve' to open the UI in your browser."
