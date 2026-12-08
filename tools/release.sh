#!/bin/sh
# The IPK a release ships: at the version in pkg/appinfo.json, with the license and the third-party notices beside
# the binary, and no paths of this machine in it (panic locations name their source files).
set -e
cd "$(dirname "$0")/.."
export RUSTFLAGS="--remap-path-prefix=$HOME/.cargo/registry/src=/cargo --remap-path-prefix=$HOME/.cargo/git/checkouts=/cargo-git --remap-path-prefix=$(pwd)=/kipper"
./tools/fetch-fonts.sh
[ -f build/libass/libass.so ] || ./tools/build-libass.sh
KIPPER_ICONS=open ./tools/build.sh
cp LICENSE THIRD-PARTY-NOTICES.md build/app/
mkdir -p build/app/licenses
cp assets/icons/LICENSE-framework7-icons.txt build/app/licenses/framework7-icons-MIT.txt
cp assets/fonts/Inter-OFL.txt build/app/licenses/inter-OFL.txt
# every crate's license (the app's own crates out)
cargo tree -p kipper -e normal --target armv7-unknown-linux-gnueabi --prefix none -f "{p} — {l}" \
	| grep -v '^kipper' | sed 's| (/[^)]*)||' | sort -u > build/app/licenses/crates.txt
./tools/package.sh
