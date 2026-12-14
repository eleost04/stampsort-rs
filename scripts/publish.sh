#!/bin/sh
# Run after packaging and pushing the version tag. Never upload the entire dist directory.
set -eu
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["package"]["version"])')
tag="v$version"
test "$(git rev-parse HEAD)" = "$(git rev-parse "$tag^{commit}")"
test -z "$(git status --porcelain --untracked-files=no)"
test "$(gh repo view --json nameWithOwner -q .nameWithOwner)" = eleost04/stampsort-rs
python3 scripts/manifest.py
cargo test --locked --release packaged_manifest -- --ignored
(
    cd dist
    set -- "stampsort-rs-$tag-setup.exe" "stampsort-rs-$tag-windows-x64.zip" "stampsort-rs-$tag-linux-x86_64.tar.gz" latest.json
    sums="SHA256SUMS-$tag.txt"
    sha256sum "$@" > "$sums"
    notes=$(python3 -c 'import json; print(json.load(open("latest.json"))["notes"])')
    gh release create "$tag" --verify-tag --title "StampSort RS $tag" --notes "$notes" "$@" "$sums"
)
cargo test --locked --release published_update -- --ignored
