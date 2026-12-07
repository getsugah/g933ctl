#!/bin/sh
# Build the release binary inside a Fedora container (links against Fedora's GTK4 / libadwaita),
# then package the .rpm on the host with cargo-generate-rpm.
#
#   packaging/build-fedora.sh [fedora release, default 44]
set -eu
REL=${1:-44}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
podman run --rm -v "$ROOT":/src:Z -w /src \
    -v g933ctl-cargo:/root/.cargo/registry \
    registry.fedoraproject.org/fedora:"$REL" sh -c '
        dnf -y -q install cargo rust gtk4-devel libadwaita-devel >/dev/null &&
        CARGO_TARGET_DIR=/src/target/fedora cargo build --release --locked'
mkdir -p "$ROOT/target/release"
cp "$ROOT/target/fedora/release/g933ctl" "$ROOT/target/release/g933ctl"
cd "$ROOT" && cargo generate-rpm --auto-req no
ls -l "$ROOT"/target/generate-rpm/*.rpm
