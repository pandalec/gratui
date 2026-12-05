#!/usr/bin/env bash
# Writes the given version into Cargo.toml and Cargo.lock. Used by
# the release CI so binaries and the repo carry the tag's version.
#
# usage: set-version.sh <version>
set -euo pipefail

cd "$(dirname "$0")/.."

new="$1"
if [[ ! "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "invalid version: $new" >&2
    exit 1
fi

# Only the [package] version line starts at column 0.
sed -i "0,/^version = /s/^version = \".*\"/version = \"${new}\"/" Cargo.toml
# Refreshes gratui's own version in Cargo.lock without touching deps.
cargo check --quiet
