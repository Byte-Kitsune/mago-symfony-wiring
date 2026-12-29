#!/usr/bin/env bash
# Check, build, tag and publish a release from this machine: tools/release.sh VERSION [--dry-run]
# A version with a suffix, such as 1.5.0-RC2, becomes a prerelease.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
version=${1:-} dry=${2:-}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ && ( -z $dry || $dry = --dry-run ) ]] || { echo "Usage: $0 VERSION [--dry-run]" >&2; exit 2; }
fail() { echo "$*" >&2; exit 1; }
tag=v$version repository=Byte-Kitsune/$(basename "$(git remote get-url origin)" .git)

[ -z "$(git status --porcelain)" ] || fail "Commit your changes first."
grep -q "VERSION = '$version'" src/*Extension.php || fail "The extension's VERSION constant is not $version."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
awk -v heading="## $version " 'index($0, "## ") == 1 { on = index($0 " ", heading) == 1; next } on' CHANGELOG.md > "$work/notes.md"
grep -q '[^[:space:]]' "$work/notes.md" || fail "CHANGELOG.md has no section for $version."
[ -z "$(git ls-remote origin "refs/tags/$tag")" ] || fail "$tag already exists on GitHub."
[ -n "$dry" ] || [ "$(gh api "repos/$repository" --jq .permissions.push)" = true ] || fail "No write access to $repository. Sign in with: gh auth login"

# Architecture Graph publishes the engine that all three packages download.
download=$(sed -n "s/.*RELEASE = '\(.*\)';.*/\1/p" src/NativeRuntime.php)
assets=()
if [[ $download = *"/$repository/"* ]]; then
    [[ $download = *"/$tag/" ]] || fail "src/NativeRuntime.php downloads from $download instead of $tag."
else
    curl -fsSL -o /dev/null "${download}mago-extension-engine-linux-x86_64.sha256" || fail "Release the engine first: $download is missing."
fi

commit=$(git rev-parse HEAD)
tools/check.sh
if [[ $download = *"/$repository/"* ]]; then
    tools/build-engine.sh "$work/assets"
    assets=("$work"/assets/*)
fi
[ "$(git rev-parse HEAD)" = "$commit" ] && [ -z "$(git status --porcelain)" ] || fail "The checkout changed during the checks."

flags=(--latest)
[[ $version != *-* ]] || flags=(--prerelease --latest=false)
if [ -n "$dry" ]; then
    echo "Dry run: would publish $repository $tag at $commit (${flags[*]}) with ${#assets[@]} files"
    exit
fi
branch=$(git symbolic-ref --short HEAD)
git tag "$tag" "$commit"
git push --atomic origin "$branch" "$tag" || { git tag -d "$tag"; fail "GitHub rejected the push; nothing was published."; }
gh release create "$tag" "${assets[@]}" --repo "$repository" --title "$version" --notes-file "$work/notes.md" "${flags[@]}"
