#!/usr/bin/env bash
# Creates a gratui release on GitHub. The tag triggers the release
# workflow, which writes the tag's version into Cargo.toml, builds,
# uploads the assets, and syncs the version back to main.
#
# usage: release.sh [version]   (no argument: patch bump)
set -euo pipefail

cd "$(dirname "$0")/.."

if [ -n "$(git status --porcelain)" ]; then
    echo "working tree is not clean" >&2
    exit 1
fi
if [ "$(git branch --show-current)" != "main" ]; then
    echo "not on main" >&2
    exit 1
fi
if [ "$(git rev-parse main)" != "$(git rev-parse origin/main)" ]; then
    echo "local main is not pushed" >&2
    exit 1
fi

current="$(grep -m1 '^version = ' Cargo.toml | cut -d'"' -f2)"
if [ $# -gt 0 ]; then
    new="$1"
else
    IFS='.' read -r major minor patch <<<"$current"
    new="${major}.${minor}.$((patch + 1))"
fi
if [[ ! "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "invalid version: $new" >&2
    exit 1
fi
if git ls-remote --exit-code --tags origin "refs/tags/v${new}" >/dev/null; then
    echo "v${new} already exists" >&2
    exit 1
fi

cargo test --quiet

gh release create "v${new}" --target main \
    --title "v${new}" \
    --generate-notes

echo "released v${new}; watch with:"
echo "  gh run watch"
