#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
set -eu
cd "$(dirname "$0")/../.."
: "${CARGO_BUILD_JOBS:=2}"
export CARGO_BUILD_JOBS
set -- -p nocue-app -p nocue-service -p nocuectl -p fake-pc -p hardware-check
cargo build --profile deck --locked "$@"
out=artifacts/linux
mkdir -p "$out"
python3 installer/linux/licenses.py "$out/licenses.txt" "$@"
# Older packages used noCUE and nocue in the same directory. Retire the old GUI
# before installing the launcher, including on case-insensitive storage.
rm -f -- "$out/noCUE"
install -m755 "${CARGO_TARGET_DIR:-target}/deck/noCUE" "$out/nocue-app"
for bin in nocue-service nocuectl fake-pc hardware-check; do
    install -m755 "${CARGO_TARGET_DIR:-target}/deck/$bin" "$out/$bin"
done
install -m755 installer/linux/nocue "$out/nocue"
install -m644 LICENSE "$out/LICENSE.txt"
install -m644 THIRD-PARTY.md docs/LINUX.md installer/linux/nocue.desktop docs/images/nocue.svg "$out/"
