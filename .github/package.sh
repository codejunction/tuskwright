#!/usr/bin/env bash
# Packs what was built for TARGET into the folder OUT, as a release has it: the CLI, and the plugins
# that `tuskwright install plugin` downloads.
#   .github/package.sh TARGET OUT
set -euo pipefail
target=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
cd "$(dirname "$0")/.."
root=$PWD

cli=tuskwright/target/$target/release
plugins=plugins/providers/target/$target/release
exe=""
case "$target" in *windows*) exe=.exe ;; esac

if [ -n "$exe" ]; then
  7z a -tzip "$out/tuskwright-$target.zip" "./$cli/tuskwright.exe" LICENSE NOTICE README.md
else
  tar -czf "$out/tuskwright-$target.tar.gz" -C "$cli" tuskwright -C "$root" LICENSE NOTICE README.md
fi

programs=()
for f in plugins/providers/src/bin/*.rs; do
  programs+=("$(basename "$f" .rs)$exe")
done
# Through standard output: GNU tar takes the C: of a Windows path for another computer.
tar -czf - -C "$plugins" "${programs[@]}" -C "$root" LICENSE NOTICE > "$out/tuskwright-plugins-$target.tar.gz"

cd "$out"
for f in "tuskwright-$target".* "tuskwright-plugins-$target".tar.gz; do
  case "$f" in *.sha256) continue ;; esac
  if command -v sha256sum >/dev/null; then sha256sum "$f"; else shasum -a 256 "$f"; fi > "$f.sha256"
done
ls -l
