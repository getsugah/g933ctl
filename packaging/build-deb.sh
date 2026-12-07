#!/bin/sh
# Build the release binary inside an Ubuntu 24.04 container (oldest supported GTK 4.14 /
# libadwaita 1.5 / glibc 2.39), then package the .deb on the host with cargo-deb.
#
#   packaging/build-deb.sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
podman run --rm -v "$ROOT":/src:Z -w /src \
    -v g933ctl-cargo-ubuntu:/root/.cargo \
    -v g933ctl-rustup-ubuntu:/root/.rustup \
    docker.io/library/ubuntu:24.04 sh -c '
        export DEBIAN_FRONTEND=noninteractive
        apt-get -qq update >/dev/null &&
        apt-get -qq install -y curl build-essential pkg-config libgtk-4-dev libadwaita-1-dev >/dev/null &&
        if [ ! -x /root/.cargo/bin/cargo ]; then
            curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal >/dev/null
        fi &&
        /root/.cargo/bin/rustup default stable >/dev/null 2>&1 &&
        CARGO_TARGET_DIR=/src/target/ubuntu /root/.cargo/bin/cargo build --release --locked'
mkdir -p "$ROOT/target/release"
cp "$ROOT/target/ubuntu/release/g933ctl" "$ROOT/target/release/g933ctl"
cd "$ROOT" && cargo deb --no-build --no-strip
ls -l "$ROOT"/target/debian/*.deb
