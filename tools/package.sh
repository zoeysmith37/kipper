#!/bin/sh
# build/app -> build/org.kipper.tv_<version>_arm.ipk, with LG's ares-package (npm i -g @webos-tools/cli, or set ARES
# to the folder its binaries are in).
set -e
cd "$(dirname "$0")/.."
if [ -n "$ARES" ]; then PACKAGE="$ARES/ares-package"; else PACKAGE=ares-package; fi
rm -f build/*.ipk
"$PACKAGE" --no-minify build/app -o build/ | tail -1
ls build/*.ipk
