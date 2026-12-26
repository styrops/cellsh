#!/bin/sh
# Makes a signed package that `cellsh install` takes. FOLDER has bank.yaml and
# index.md, and maybe rules/NAME.rules. The key is made the first time. CELLSH
# can say where cellsh is, and KEY which key to use.
# usage: sdk/package.sh FOLDER NAME PROGRAM VERSION OUTPUT
set -eu
[ $# -eq 5 ] || { sed -n 's/^# usage/usage/p' "$0" >&2; exit 2; }
source=$1 name=$2 program=$3 version=$4 output=$5
cellsh=${CELLSH:-$(dirname "$0")/../bin/cellsh}
key=${KEY:-${XDG_CONFIG_HOME:-$HOME/.config}/cellsh/key}

folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
new=$folder/new
mkdir -p "$new" "$(dirname "$output")"
cp -r "$source/." "$new"
mkdir -p "$new/bin"
cp "$program" "$new/bin/$name"
# A bank has no files marked as executable. cellsh looks at what is in them.
chmod -x "$new/bin/$name"

if [ -e "$output" ]; then
    # A release never changes, so another program needs another version.
    "$cellsh" bank open "$output" "$folder/old" > "$folder/log"
    for part in bin rules; do
        [ -e "$new/$part" ] || [ -e "$folder/old/$part" ] || continue
        if ! diff -r "$folder/old/$part" "$new/$part" > "$folder/log" 2>&1; then
            echo "$output holds an older $name. Give a new version, as in: make package VERSION=1.0.0" >&2
            exit 1
        fi
    done
    echo "$output is up to date"
else
    if [ ! -e "$key" ]; then
        (umask 077 && mkdir -p "$(dirname "$key")")
        "$cellsh" bank new-key "$key" > "$folder/log"
        echo "Made a new key: $key"
        echo "Keep it safe. Whoever has it can publish as you."
    fi
    git -C "$new" init -q
    git -C "$new" add --force .
    git -C "$new" -c user.name=cellsh -c user.email=cellsh@localhost -c commit.gpgsign=false \
        commit -q --no-verify -m "$name $version"
    "$cellsh" bank export "$new" "$output" --version "$version" --key "$key" > "$folder/log"
    echo "Made $output"
fi
publisher=$("$cellsh" bank show "$output" | sed -n 's/^publisher *//p')
printf '\nInstall it with:\n\n    cellsh install CELL %s --publisher %s\n' "$output" "$publisher"
