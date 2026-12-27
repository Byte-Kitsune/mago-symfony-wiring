#!/usr/bin/env bash
# Run every check locally: tools/check.sh [MAGO_VERSION...] (default: the supported floor and the latest 1.x)
# Works on a temporary copy, so vendor/ and composer.lock in this checkout stay untouched.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -gt 0 ] || set -- 1.70.0 ^1.70
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$root/native/target}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
copy=$work/$(basename "$root")
mkdir "$copy"
(cd "$root" && git ls-files -z --cached --others --exclude-standard | while IFS= read -r -d '' f; do [ ! -e "$f" ] || printf '%s\0' "$f"; done | tar -c --null -T -) | tar -x -C "$copy"
cd "$copy"
unset MAGO_NATIVE_ENGINE MAGO_NATIVE_STRICT MAGO_EXTENSION_BACKEND
skipped=()

step() {
    local log=$work/step.log start=$SECONDS
    if "$@" > "$log" 2>&1; then echo "  ok   $(( SECONDS - start ))s  $*"; else echo "  FAIL $*"; tail -n 60 "$log"; exit 1; fi
}

echo "Native engine"
step "$root/tools/build-engine.sh" "$work/assets" linux-x86_64 linux-x86_64-musl
manifest=native/Cargo.toml
step cargo fmt --manifest-path $manifest -- --check
step cargo clippy --locked --manifest-path $manifest --all-targets -- -D warnings
step cargo test --locked --manifest-path $manifest

echo "Dependencies"
step composer validate --strict --no-check-publish
step composer audit --locked --format=plain

# The Alpine test mounts only the checkout.
mkdir engines
cp "$work"/assets/mago-extension-engine-linux-x86_64{,-musl} engines/
export GITHUB_WORKSPACE=$copy
for mago; do
    echo "Mago $mago"
    step composer update --with "carthage-software/mago:$mago" --no-interaction --prefer-dist --no-plugins --no-scripts
    for backend in rust php; do
        echo " $backend backend"
        export MAGO_NATIVE_ENGINE=$copy/engines/mago-extension-engine-linux-x86_64 MAGO_NATIVE_STRICT=1
        if [ $backend = php ]; then
            unset MAGO_NATIVE_ENGINE MAGO_NATIVE_STRICT; export MAGO_EXTENSION_BACKEND=php
        else
            unset MAGO_EXTENSION_BACKEND
        fi
        while IFS= read -r command; do
            [ -n "$command" ] || continue
            case $command in \#*) continue ;; rust:*) [ $backend = rust ] || continue; command=${command#rust: } ;; esac
            step sh -c "$command" < /dev/null
        done < tests/steps.txt
    done
done

unset MAGO_EXTENSION_BACKEND
export MAGO_NATIVE_ENGINE=$copy/engines/mago-extension-engine-linux-x86_64-musl MAGO_NATIVE_STRICT=1
echo "Static musl engine"
step sh -c "sh tests/smoke.sh"
if docker info >/dev/null 2>&1; then step sh tests/alpine-native-smoke.sh; else skipped+=("Alpine test (Docker is not running)"); fi
[ ${#skipped[@]} -eq 0 ] || printf 'SKIPPED: %s\n' "${skipped[@]}"
echo "All checks passed"
