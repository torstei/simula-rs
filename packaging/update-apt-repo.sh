#!/bin/sh
# Adds packages to the apt repository served from GitHub Pages, and writes
# its indices again, signed.
#
#   packaging/update-apt-repo.sh REPO DEB...
#
# REPO is a checkout of the gh-pages branch.  The signing key is the only
# secret key in gpg's keyring.  Needs apt-ftparchive (apt-utils) and gpg.
# Run from the top of the repository.
set -e
repo=$1
shift
[ -d "$repo" ] && [ $# -gt 0 ] || {
    echo "usage: $0 REPO DEB..." >&2
    exit 2
}

pool="$repo/pool/main/s/simc"
mkdir -p "$pool"
for deb in "$@"; do
    cp "$deb" "$pool/"
done

dists="$repo/dists/stable"
for arch in amd64 arm64; do
    dir="$dists/main/binary-$arch"
    mkdir -p "$dir"
    (cd "$repo" && apt-ftparchive --arch "$arch" packages pool) > "$dir/Packages"
    gzip -9nkf "$dir/Packages"
done
(cd "$dists" && apt-ftparchive \
    -o APT::FTPArchive::Release::Origin=simula-rs \
    -o APT::FTPArchive::Release::Label=simula-rs \
    -o APT::FTPArchive::Release::Suite=stable \
    -o APT::FTPArchive::Release::Codename=stable \
    -o APT::FTPArchive::Release::Architectures="amd64 arm64" \
    -o APT::FTPArchive::Release::Components=main \
    -o APT::FTPArchive::Release::Description="simc, the Simula compiler of simula-rs" \
    release . > Release.new && mv Release.new Release)
rm -f "$dists/InRelease" "$dists/Release.gpg"
gpg --batch --yes --clearsign -o "$dists/InRelease" "$dists/Release"
gpg --batch --yes --armor --detach-sign -o "$dists/Release.gpg" "$dists/Release"

gpg --batch --yes --export -o "$repo/simula-rs.gpg"
gpg --batch --yes --armor --export -o "$repo/simula-rs.asc"
cp packaging/apt-index.html "$repo/index.html"
touch "$repo/.nojekyll"
