#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
cd "$(dirname "$0")/../.."
: "${CARGO_BUILD_JOBS:=2}"
export CARGO_BUILD_JOBS
cargo build --profile deck --locked -p nocue-app -p nocue-service -p nocuectl -p fake-pc -p hardware-check
out=artifacts/linux
mkdir -p "$out"
for bin in noCUE nocue-service nocuectl fake-pc hardware-check; do
    install -m755 "${CARGO_TARGET_DIR:-target}/deck/$bin" "$out/$bin"
done
install -m755 installer/linux/nocue "$out/nocue"
install -m644 LICENSE "$out/LICENSE.txt"
install -m644 THIRD-PARTY.md docs/LINUX.md "$out/"
