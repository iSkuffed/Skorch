#!/usr/bin/env bash
# Builds, signs and publishes the Windows release of the version in Cargo.toml.
#
#     ./release.sh notes.md            publish it (the commit must be pushed)
#     ./release.sh                     only build and sign, into $OUT
#
# Skorch updates itself from what this uploads, see app/src/editor/update.rs. Losing the key means
# no installed copy can update again.
set -euo pipefail
cd "$(dirname "$0")"
KEY=${KEY:-$HOME/.config/skorch-release/minisign.key}
OUT=${OUT:-$HOME/tmp-overflow/skorch-win/target}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

if [ $# -gt 0 ]; then
    git fetch -q origin main
    [ -z "$(git status --porcelain)" ] || { echo "commit your changes first"; exit 1; }
    [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || { echo "push first"; exit 1; }
fi

RUSTFLAGS="-C target-feature=+crt-static" CARGO_TARGET_DIR=$OUT \
    cargo xwin build --release --locked --target x86_64-pc-windows-msvc -p skorch
exe=$OUT/x86_64-pc-windows-msvc/release/skorch.exe
minisign -S -s "$KEY" -m "$exe" -x "$exe.minisig" -t "skorch $version"
# against the key the app has in it, not the one beside the secret key
minisign -V -m "$exe" -x "$exe.minisig" \
    -P "$(sed -n 's/^const PUBLIC_KEY: &str = "\(.*\)";/\1/p' app/src/editor/update.rs)"

[ $# -gt 0 ] || exit 0
gh release create "v$version" "$exe" "$exe.minisig" \
    --target "$(git rev-parse HEAD)" --title "Skorch $version" --notes-file "$1"
