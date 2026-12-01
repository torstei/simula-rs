#!/bin/sh
# Regenerates tests/programs/*.expected by compiling each program with cim,
# the reference implementation, and NAME.stderr for each program that ends in
# a run-time error.  Programs whose first line says their expected output is
# written by hand are skipped.  Also regenerates main.expected in each
# directory of tests/modules, compiling its modules in the order its modules
# file gives and linking its C files; a directory is skipped when the first
# line of one of its Simula files says its expected output is written by hand.
# Run from anywhere; needs cim on PATH.
set -e
tests=$(cd "$(dirname "$0")" && pwd)
dir="$tests/programs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Standard output without the report of its collections cim adds at the end.
strip_gc() {
    awk '{ line[NR] = $0 }
         END {
             n = NR
             if (n > 0 && line[n] ~ /^[0-9]+ garbage collection\(s\) in .* seconds\.$/) {
                 n--
                 if (n > 0 && line[n] == "") n--
             }
             for (i = 1; i <= n; i++) print line[i]
         }' "$1"
}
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
    # NAME.env gives variables to add to the environment, NAME=VALUE.
    vars=/dev/null
    [ -f "$dir/$name.env" ] && vars="$dir/$name.env"
    # cim reports its collections on standard output at the end.
    if (cd "$work" && while IFS= read -r var; do export "$var"; done < "$vars" && "./$name" "$@") < "$input" > "$work/stdout" 2> "$work/stderr"; then
        status=0
    else
        status=1
    fi
    strip_gc "$work/stdout" > "$dir/$name.expected"
    if [ $status = 0 ]; then
        rm -f "$dir/$name.stderr"
        echo "updated $name.expected"
    else
        cp "$work/stderr" "$dir/$name.stderr"
        echo "updated $name.expected and $name.stderr"
    fi
done

for case in "$tests"/modules/*/; do
    name=$(basename "$case")
    if head -qn 1 "$case"*.sim | grep -q '^! Expected output written by hand'; then
        echo "skipped modules/$name, whose expected output is written by hand"
        continue
    fi
    build="$work/modules-$name"
    mkdir "$build"
    cp "$case"*.sim "$build/"
    objects=
    for c in "$case"*.c; do
        [ -f "$c" ] || continue
        o="$build/$(basename "$c" .c).o"
        cc -c "$c" -o "$o"
        objects="$objects $o"
    done
    for m in $(cat "$case/modules"); do
        if ! (cd "$build" && cim -q -c "$m.sim" >/dev/null 2>&1); then
            echo "cim failed on module $m of $name" >&2
            (cd "$build" && cim -c "$m.sim") >&2 || true
            exit 1
        fi
    done
    if ! (cd "$build" && cim -q main.sim $objects >/dev/null 2>&1); then
        echo "cim failed on main.sim of $name" >&2
        (cd "$build" && cim main.sim) >&2 || true
        exit 1
    fi
    (cd "$build" && ./main) > "$work/stdout" 2>/dev/null || true
    strip_gc "$work/stdout" > "$case/main.expected"
    echo "updated modules/$name/main.expected"
done
