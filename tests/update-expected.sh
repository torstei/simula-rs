#!/bin/sh
# Regenerates tests/programs/*.expected by compiling each program with cim,
# the reference implementation, and NAME.stderr for each program that ends in
# a run-time error.  Programs whose first line says their expected output is
# written by hand are skipped.  Run from anywhere; needs cim on PATH.
set -e
dir=$(cd "$(dirname "$0")/programs" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for src in "$dir"/*.sim; do
    name=$(basename "$src" .sim)
    if grep -q '^! Expected output written by hand' "$src"; then
        echo "skipped $name.sim, whose expected output is written by hand"
        continue
    fi
    cp "$src" "$work/"
    if ! (cd "$work" && cim -q "$name.sim" >/dev/null 2>&1); then
        echo "cim failed on $name.sim" >&2
        (cd "$work" && cim "$name.sim") >&2 || true
        exit 1
    fi
    input=/dev/null
    [ -f "$dir/$name.input" ] && input="$dir/$name.input"
    # NAME.args gives the arguments, one per line.
    set --
    if [ -f "$dir/$name.args" ]; then
        while IFS= read -r arg; do set -- "$@" "$arg"; done < "$dir/$name.args"
    fi
    # cim reports its collections on standard output at the end.
    if (cd "$work" && "./$name" "$@") < "$input" > "$work/stdout" 2> "$work/stderr"; then
        status=0
    else
        status=1
    fi
    awk '{ line[NR] = $0 }
         END {
             n = NR
             if (n > 0 && line[n] ~ /^[0-9]+ garbage collection\(s\) in .* seconds\.$/) {
                 n--
                 if (n > 0 && line[n] == "") n--
             }
             for (i = 1; i <= n; i++) print line[i]
         }' "$work/stdout" > "$dir/$name.expected"
    if [ $status = 0 ]; then
        rm -f "$dir/$name.stderr"
        echo "updated $name.expected"
    else
        cp "$work/stderr" "$dir/$name.stderr"
        echo "updated $name.expected and $name.stderr"
    fi
done
