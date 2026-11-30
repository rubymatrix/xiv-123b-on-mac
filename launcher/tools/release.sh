#!/bin/bash
# Release the launcher: checks the version, tags this commit v<version> and pushes the tag. The tag
# runs .github/workflows/release.yml, which builds macOS, Windows and Linux and publishes them as a
# release of the client's public repository (on-anything/xiv-on-anything), where installed launchers
# look for updates. Only launcher builds are full releases there: mark any other release on it a
# pre-release, or launchers take it for an update.
#
#   tools/release.sh       release v<version> from src-tauri/tauri.conf.json
#
# Bump "version" in src-tauri/tauri.conf.json and Cargo.toml, and commit, first.
# XIV_LAUNCHER_PUBLIC overrides the public repository it checks.
set -euo pipefail
cd "$(dirname "$0")/.."

public="${XIV_LAUNCHER_PUBLIC:-on-anything/xiv-on-anything}"
version="$(python3 -c 'import json; print(json.load(open("src-tauri/tauri.conf.json"))["version"])')"
tag="v$version"
cargo_version="$(sed -n 's/^version = "\(.*\)"/\1/p' src-tauri/Cargo.toml | head -1)"
if [ "$cargo_version" != "$version" ]; then
    echo "tauri.conf.json says $version, Cargo.toml $cargo_version: make them the same." >&2
    exit 1
fi
if [ -n "$(git status --porcelain)" ]; then
    echo "Commit the changes first: a release is built from a commit." >&2
    exit 1
fi
# a draft is a failed run's, which the workflow reuses
if [ "$(gh release view "$tag" --repo "$public" --json isDraft -q .isDraft 2>/dev/null)" = false ]; then
    echo "$public already has $tag: bump \"version\" in src-tauri/tauri.conf.json." >&2
    exit 1
fi
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    echo "$tag is tagged here already (a release that failed?): delete the tag, or bump the version." >&2
    exit 1
fi
git push origin HEAD
git tag -a "$tag" -m "XIV on Anything launcher $version"
git push origin "$tag"
repo="$(gh repo view --json nameWithOwner -q .nameWithOwner)"
echo "Building $tag: https://github.com/$repo/actions (publishes to https://github.com/$public/releases/tag/$tag)"
