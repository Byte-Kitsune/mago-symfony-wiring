#!/usr/bin/env bash
# Build native engine release binaries on Linux: tools/build-engine.sh OUTPUT_DIR [PLATFORM...]
# macOS is missing: linking needs the Apple SDK. Mac users run "bin/install-native.php --build".
# zig supplies the linkers and C libraries, so glibc builds run on glibc 2.28+ whatever this machine uses.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -ge 1 ] || { echo "Usage: $0 OUTPUT_DIR [PLATFORM...]" >&2; exit 2; }
mkdir -p "$1"; output=$(cd "$1" && pwd); shift
[ $# -gt 0 ] || set -- linux-x86_64 linux-arm64 linux-x86_64-musl linux-arm64-musl

export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0}
rustup toolchain install "$RUSTUP_TOOLCHAIN" --no-self-update --profile minimal --component clippy --component rustfmt >/dev/null

zig=0.17.1 zigbuild=0.25.1
tools=${XDG_CACHE_HOME:-$HOME/.cache}/mago-extension-tools/zig-$zig-zigbuild-$zigbuild
if [ ! -e "$tools/ready" ]; then
    rm -rf "$tools"
    python3 -m venv "$tools"
    "$tools/bin/pip" install --quiet --disable-pip-version-check "ziglang==$zig" "cargo-zigbuild==$zigbuild"
    touch "$tools/ready"
fi
export PATH="$tools/bin:$PATH" CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$root/native/target}

for platform; do
    case $platform in
        linux-x86_64) target=x86_64-unknown-linux-gnu suffix=.2.28 ;;
        linux-arm64) target=aarch64-unknown-linux-gnu suffix=.2.28 ;;
        linux-x86_64-musl) target=x86_64-unknown-linux-musl suffix= ;;
        linux-arm64-musl) target=aarch64-unknown-linux-musl suffix= ;;
        *) echo "Unknown platform: $platform" >&2; exit 2 ;;
    esac
    echo "Building $platform"
    rustup target add --toolchain "$RUSTUP_TOOLCHAIN" "$target" >/dev/null
    cargo zigbuild --quiet --release --locked --manifest-path "$root/native/Cargo.toml" --target "$target$suffix"
    asset=mago-extension-engine-$platform
    cp "$CARGO_TARGET_DIR/$target/release/mago-extension-engine" "$output/$asset"
    python3 "$root/tests/assert-native-binary.py" "$platform" "$output/$asset"
    (cd "$output" && sha256sum "$asset" > "$asset.sha256")
done
