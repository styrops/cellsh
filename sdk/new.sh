#!/bin/sh
# Begins a new program: a copy of sdk/template with another name.
# usage: sdk/new.sh NAME FOLDER
set -eu
[ $# -eq 2 ] || { sed -n 's/^# usage/usage/p' "$0" >&2; exit 2; }
name=$1 folder=$2
case $name in
    [!a-z]* | *[!a-z0-9-]* | '') echo "$name: a name has small letters, digits and -" >&2; exit 2 ;;
esac
[ ! -e "$folder" ] || { echo "$folder is there already" >&2; exit 1; }
sdk=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$folder"
folder=$(cd "$folder" && pwd)
for file in $(cd "$sdk/template" && git ls-files --cached --others --exclude-standard); do
    to=$folder/$(echo "$file" | sed "s/belt/$name/")
    mkdir -p "$(dirname "$to")"
    sed "s/belt/$name/g" "$sdk/template/$file" > "$to"
done
# Where cellsh is, seen from there.
repo=$(realpath --relative-to="$folder" "$sdk/..")
sed -i "s|path = \"../cell\"|path = \"$repo/sdk/cell\"|" "$folder/Cargo.toml"
sed -i "s|^CELLSH_REPO ?= .*|CELLSH_REPO ?= \$(CURDIR)/$repo|" "$folder/Makefile"
echo "Made $folder. Try it with: make -C $folder test"
