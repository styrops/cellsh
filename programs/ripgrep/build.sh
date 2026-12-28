#!/bin/bash
# Builds ripgrep for a cell: the released one, with one small change.
# usage: build.sh FOLDER, where the program ends up as rg.wasm
set -euo pipefail

version=16.0.0
sum=bc0622e53bb9c097500ebbd2db7f00e4ec332cd1a2432cad3f127ee21655f41b
here=$(cd "$(dirname "$0")" && pwd)
folder=$1
# macOS may only have shasum, and its own sha256sum cannot check.
hash() { if command -v sha256sum > /dev/null; then sha256sum; else shasum -a 256; fi < "$1" | cut -d ' ' -f 1; }
done="$folder/$version-$(hash "$here/cell.patch" | cut -c 1-16)"
[ -f "$folder/rg.wasm" ] && [ -f "$done" ] && exit

rm -rf "$folder"
mkdir -p "$folder"
curl -fsSL "https://static.crates.io/crates/ripgrep/ripgrep-$version.crate" -o "$folder/source"
[ "$(hash "$folder/source")" = "$sum" ] || { echo "ripgrep $version is not what it should be" >&2; exit 1; }
tar -xzf "$folder/source" -C "$folder"
source="$folder/ripgrep-$version"
# Apart from the workspace that this folder is in.
printf '\n[workspace]\n' >> "$source/Cargo.toml"
patch -s -d "$source" -p 1 < "$here/cell.patch"
CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=true CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
CARGO_PROFILE_RELEASE_PANIC=abort CARGO_PROFILE_RELEASE_STRIP=true CARGO_PROFILE_RELEASE_DEBUG=0 \
    cargo build --release --locked --manifest-path "$source/Cargo.toml" --target wasm32-wasip1 --target-dir "$folder/target"
cp "$folder/target/wasm32-wasip1/release/rg.wasm" "$folder/"
touch "$done"
