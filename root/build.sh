#!/bin/sh
# Makes a signed bank with the programs of cellsh, for `cellsh --root`. Makes
# the key too if there is none.
# usage: root/build.sh CELLSH KEYFILE VERSION OUTPUT
set -eu
[ $# -eq 4 ] || { sed -n 's/^# usage/usage/p' "$0" >&2; exit 2; }
cellsh=$1 key=$2 version=$3 output=$4
source=$(dirname "$0")

folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
new=$folder/new
mkdir -p "$new/bin" "$new/rules"
cp "$source/bank.yaml" "$source/index.md" "$new"
for program in "$(dirname "$cellsh")"/programs/*.wasm; do
    cp "$program" "$new/bin/$(basename "$program" .wasm)"
done
# Such as another name for one of them.
for script in "$(dirname "$cellsh")"/programs/*.sh; do
    [ -e "$script" ] || continue
    cp "$script" "$new/bin/$(basename "$script" .sh)"
done
# A bank has no files marked as executable. cellsh looks at what is in them.
chmod -x "$new"/bin/*
# Those that some of them suggest.
for rules in "$(dirname "$cellsh")"/programs/*.rules; do
    [ -e "$rules" ] || continue
    cp "$rules" "$new/rules"
done

if [ -e "$output" ]; then
    # A release never changes, so other programs need another version.
    "$cellsh" bank open "$output" "$folder/old" > "$folder/log"
    mkdir -p "$folder/old/rules"
    if ! { diff -r "$folder/old/bin" "$new/bin" && diff -r "$folder/old/rules" "$new/rules"; } > "$folder/log"; then
        echo "$output holds older programs. Give a new version, as in: make root VERSION=1.0.0" >&2
        exit 1
    fi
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
        commit -q --no-verify -m "Programs of cellsh $version"
    "$cellsh" bank export "$new" "$output" --version "$version" --key "$key" > "$folder/log"
    echo "Made $output"
fi
publisher=$("$cellsh" bank show "$output" | sed -n 's/^publisher *//p')
printf '\nStart a cell with:\n\n    %s --root %s --publisher %s\n' "$cellsh" "$output" "$publisher"
