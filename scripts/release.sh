#!/usr/bin/env bash
# Tags a gratui release. The release CI derives the version from the
# tag, builds, and creates the GitHub release with its assets in one
# step (.github/workflows/release.yml) — that way the flow also works
# with immutable releases enabled.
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

git tag "v${new}"

echo "tagged v${new}; publish with:"
echo "  git push origin v${new}"
