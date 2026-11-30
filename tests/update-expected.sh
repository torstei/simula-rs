#!/bin/sh
# Regenerates tests/programs/*.expected by compiling each program with cim,
# the reference implementation, and NAME.stderr for each program that ends in
# a run-time error.  Run from anywhere; needs cim on PATH.
set -e
dir=$(cd "$(dirname "$0")/programs" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for src in "$dir"/*.sim; do
    name=$(basename "$src" .sim)
    cp "$src" "$work/"
    if ! (cd "$work" && cim -q "$name.sim" >/dev/null 2>&1); then
        echo "cim failed on $name.sim" >&2
        (cd "$work" && cim "$name.sim") >&2 || true
        exit 1
    fi
    input=/dev/null
    [ -f "$dir/$name.input" ] && input="$dir/$name.input"
    if (cd "$work" && "./$name") < "$input" > "$dir/$name.expected" 2> "$work/stderr"; then
        rm -f "$dir/$name.stderr"
        echo "updated $name.expected"
    else
        cp "$work/stderr" "$dir/$name.stderr"
        echo "updated $name.expected and $name.stderr"
    fi
done
