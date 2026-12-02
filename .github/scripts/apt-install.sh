#!/usr/bin/env bash
# Usage: apt-install.sh DIR PACKAGE...
# Installs the packages and their dependencies from the .deb files in DIR.
# An empty DIR is filled from the Ubuntu archive first, so caching DIR lets
# later runs install without reaching the archive.
set -euo pipefail

dir=$1
shift
mkdir -p "$dir"

if ! compgen -G "$dir/*.deb" > /dev/null; then
  sudo apt-get update
  sudo apt-get install -y --download-only -o "Dir::Cache::archives=$dir" "$@"
  sudo chown -R "$(id -u):$(id -g)" "$dir"
fi

sudo dpkg -i "$dir"/*.deb
