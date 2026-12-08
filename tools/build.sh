#!/bin/sh
# Release build for the TV (armv7, glibc 2.28: webOS 4.x onwards) and the folder ares-package turns into an IPK:
# build/app. Needs the armv7-unknown-linux-gnueabi target, zig and cargo-zigbuild.
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
cargo zigbuild -p kipper --release --target armv7-unknown-linux-gnueabi.2.28
rm -rf build/app && mkdir -p build/app/assets/fonts
cp target/armv7-unknown-linux-gnueabi/release/kipper build/app/kipper
cp pkg/appinfo.json pkg/icon.png pkg/largeIcon.png build/app/
cp assets/fonts/Inter-OFL.txt build/app/assets/fonts/
echo "build/app: $(du -sh build/app | cut -f1)"
