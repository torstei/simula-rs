#!/bin/sh
# Fetches the Portable Simula TestBatch at the commit in COMMIT, once, into
# $SIMC_TESTBATCH, by default ~/.cache/simula-rs/testbatch-COMMIT, keeping
# only the files SHA256SUMS lists.  Every run checks those files against
# SHA256SUMS, so only the reviewed programs are ever compiled and run.
# Prints the directory.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=https://github.com/portablesimula/TestBatch
commit=$(cat "$here/COMMIT")
dir=${SIMC_TESTBATCH:-${XDG_CACHE_HOME:-$HOME/.cache}/simula-rs/testbatch-$commit}

if [ ! -d "$dir" ]; then
    clone=$(mktemp -d)
    trap 'rm -rf "$clone"' EXIT
    git -C "$clone" init -q
    git -C "$clone" fetch -q --depth 1 "$repo" "$commit"
    git -C "$clone" checkout -q FETCH_HEAD
    rm -rf "$dir.new"
    mkdir -p "$dir.new"
    awk '{ print $2 }' "$here/SHA256SUMS" | while IFS= read -r f; do
        cp "$clone/$f" "$dir.new/"
    done
    (cd "$dir.new" && sha256sum --check --strict --quiet "$here/SHA256SUMS")
    mv "$dir.new" "$dir"
else
    (cd "$dir" && sha256sum --check --strict --quiet "$here/SHA256SUMS")
fi
echo "$dir"
