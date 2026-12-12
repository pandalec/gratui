#!/usr/bin/env bash
# Releases gratui: bumps the version on main through a signed PR,
# then tags the merged commit. The release CI derives the version
# from the tag, builds, publishes the GitHub release, and packages
# the Arch repo (.github/workflows/release.yml).
#
# usage: release.sh [version]   (no argument: patch bump)
set -euo pipefail

cd "$(dirname "$0")/.."

fail() { echo "release.sh: $*" >&2; exit 1; }

[ -z "$(git status --porcelain)" ] || fail "working tree is not clean"
[ "$(git branch --show-current)" = "main" ] || fail "not on main"
git fetch --quiet origin main
[ "$(git rev-parse main)" = "$(git rev-parse origin/main)" ] || fail "local main is not in sync with origin"

current="$(grep -m1 '^version = ' Cargo.toml | cut -d'"' -f2)"
if [ "$#" -gt 0 ]; then
    new="$1"
else
    IFS='.' read -r major minor patch <<<"$current"
    new="${major}.${minor}.$((patch + 1))"
fi
[[ "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "invalid version: $new"
[ "$new" != "$current" ] || fail "main already carries version $new"
if git ls-remote --exit-code --tags origin "refs/tags/v${new}" >/dev/null; then
    fail "v${new} already exists"
fi

branch="release/v${new}"
git checkout -q -B "$branch"
./scripts/set-version.sh "$new"
git add Cargo.toml Cargo.lock
git commit -q -m "release: bump version to ${new}"
git push --quiet --force origin "HEAD:refs/heads/${branch}"

gh pr create --title "release: bump version to ${new}" \
    --body "Version bump for v${new}." --head "$branch" >/dev/null || true
pr="$(gh pr list --head "$branch" --state open --json number --jq '.[0].number')"
[ -n "$pr" ] || fail "could not open the version PR"
gh pr merge "$pr" --squash --auto --delete-branch >/dev/null

echo "waiting for CI on PR #${pr} ..."
deadline=$(( $(date +%s) + 900 ))
until [ "$(gh pr view "$pr" --json state --jq .state)" = "MERGED" ]; do
    [ "$(date +%s)" -ge "$deadline" ] && fail "PR #${pr} did not merge within 15 minutes"
    sleep 15
done

git checkout -q main
git pull --quiet origin main
git branch -q -D "$branch" 2>/dev/null || true
git tag "v${new}"
git push --quiet origin "v${new}"
echo "released v${new}"
