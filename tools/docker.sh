#!/usr/bin/env bash
# Run a command of this repository in a container, so the machine only needs Docker:
#   tools/docker.sh gh auth login                 (once, before the first release)
#   tools/docker.sh tools/check.sh
#   tools/docker.sh tools/release.sh 1.2.3 --dry-run
# Toolchains, downloads and the GitHub login stay in ~/.cache/mago-extension-docker; delete it to start over.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -gt 0 ] || { echo "Usage: $0 COMMAND [ARGUMENT...]" >&2; exit 2; }
cache=${XDG_CACHE_HOME:-$HOME/.cache}/mago-extension-docker
mkdir -p "$cache/home" "$cache/tmp"
chmod 700 "$cache"

echo "Preparing the container image (the first time takes a few minutes)" >&2
docker build --quiet --tag mago-extension-tools "$root/tools/docker" >/dev/null

# Paths are the same inside and outside, because the Alpine test starts a sibling container with a mount of its own.
options=(--rm --init --user "$(id -u):$(id -g)"
    -v "$root:$root" -v "$cache:$cache" -w "$root"
    -e HOME="$cache/home" -e TMPDIR="$cache/tmp" -e CARGO_TARGET_DIR="$cache/target" -e GH_TOKEN)
[ ! -t 0 ] || options+=(-it)
socket=/var/run/docker.sock
[ ! -S $socket ] || options+=(-v "$socket:$socket" --group-add "$(stat -Lc %g $socket)")
exec docker run "${options[@]}" mago-extension-tools "$@"
