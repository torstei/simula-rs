#!/bin/sh
# Regenerates fixtures/NAME/expected, the output of each TestBatch program
# that judges no result of its own, by compiling it with cim, the reference
# implementation, and running it with the other files of fixtures/NAME
# beside it and fixtures/NAME/stdin on standard input.  A program gets an
# expected output once fixtures/NAME/expected exists, even empty.  Run from
# anywhere; needs cim on PATH, and fetches the TestBatch if need be.
set -e
here=$(cd "$(dirname "$0")" && pwd)
batch=$("$here/fetch.sh")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

for expected in "$here"/fixtures/*/expected; do
    [ -f "$expected" ] || continue
    fixtures=$(dirname "$expected")
    name=$(basename "$fixtures")
    if [ -f "$fixtures/edits" ]; then
        echo "$name has edits, which this script does not apply" >&2
        exit 1
    fi
    dir="$work/$name"
    mkdir "$dir"
    cp "$batch/$name.sim" "$dir/"
    for f in "$fixtures"/*; do
        case $(basename "$f") in
            stdin | expected) ;;
            *) cp "$f" "$dir/" ;;
        esac
    done
    if ! (cd "$dir" && cim -q "$name.sim" >/dev/null 2>&1); then
        echo "cim failed on $name.sim" >&2
        exit 1
    fi
    input=/dev/null
    [ -f "$fixtures/stdin" ] && input="$fixtures/stdin"
    (cd "$dir" && "./$name") < "$input" > "$dir/stdout" 2>/dev/null || true
    # Without the report of its collections cim adds at the end.
    awk '{ line[NR] = $0 }
         END {
             n = NR
             if (n > 0 && line[n] ~ /^[0-9]+ garbage collection\(s\) in .* seconds\.$/) {
                 n--
                 if (n > 0 && line[n] == "") n--
             }
             for (i = 1; i <= n; i++) print line[i]
         }' "$dir/stdout" > "$expected"
    echo "updated fixtures/$name/expected"
done
