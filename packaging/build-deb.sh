#!/bin/sh
# Builds the Debian package of simc.
#
#   packaging/build-deb.sh VERSION ARCH BINARY OUTDIR
#
# VERSION is the package version (0.1.0), ARCH the Debian architecture
# (amd64, arm64), BINARY the simc built for it, OUTDIR where the .deb goes.
# Run from the top of the repository.
set -e
version=$1
arch=$2
binary=$3
outdir=$4
[ -n "$version" ] && [ -n "$arch" ] && [ -f "$binary" ] && [ -n "$outdir" ] || {
    echo "usage: $0 VERSION ARCH BINARY OUTDIR" >&2
    exit 2
}

umask 022
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 0755 "$root"
install -D -m 0755 "$binary" "$root/usr/bin/simc"
strip "$root/usr/bin/simc" 2>/dev/null || true
install -d "$root/usr/share/man/man1"
gzip -9n < packaging/simc.1 > "$root/usr/share/man/man1/simc.1.gz"
install -d "$root/usr/share/doc/simc"
install -m 0644 packaging/copyright "$root/usr/share/doc/simc/copyright"
install -m 0644 README.md "$root/usr/share/doc/simc/README.md"
install -m 0644 runtime/EXCEPTION "$root/usr/share/doc/simc/EXCEPTION"
{
    printf 'simc (%s) stable; urgency=medium\n\n' "$version"
    printf '  * Release %s: https://github.com/torstei/simula-rs/releases/tag/v%s\n\n' "$version" "$version"
    printf ' -- Torstein Tauno Svendsen <torstei@gmail.com>  %s\n' "$(date -R)"
} | gzip -9n > "$root/usr/share/doc/simc/changelog.gz"

# The newest glibc symbol version the binary needs.
glibc=$(objdump -T "$root/usr/bin/simc" | sed -n 's/.*GLIBC_\([0-9][0-9.]*\).*/\1/p' | sort -t. -k1,1n -k2,2n | tail -1)

install -d "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: simc
Version: $version
Architecture: $arch
Maintainer: Torstein Tauno Svendsen <torstei@gmail.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= ${glibc:-2.34}), gcc | c-compiler, libc6-dev | libc-dev
Section: devel
Priority: optional
Homepage: https://github.com/torstei/simula-rs
Description: compiler for Simula 67, through C
 simc compiles Simula 67 programs (the 1986 standard) to native code,
 through C: classes, virtual procedures, coroutines on stacks of their own,
 SIMSET and SIMULATION, separately compiled modules, and procedures written
 in C, with a garbage collector.  The runtime is built into simc and
 compiled with each program by the C compiler.
EOF

mkdir -p "$outdir"
dpkg-deb --root-owner-group --build "$root" "$outdir/simc_${version}_${arch}.deb"
