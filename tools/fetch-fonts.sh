#!/bin/sh
# Noto Sans JP (SIL OFL 1.1), the TV's fallback for Japanese, Chinese and Korean text, into assets/fonts/fallback.
# The desktop build uses the system's fonts instead, so this is only for the IPK.
set -e
cd "$(dirname "$0")/.."
DIR=assets/fonts/fallback
mkdir -p "$DIR"
BASE=https://github.com/notofonts/noto-cjk/raw/main/Sans
[ -s "$DIR/NotoSansJP-Regular.otf" ] || curl -fsSL -o "$DIR/NotoSansJP-Regular.otf" "$BASE/SubsetOTF/JP/NotoSansJP-Regular.otf"
[ -s "$DIR/LICENSE-NotoSansCJK-OFL.txt" ] || curl -fsSL -o "$DIR/LICENSE-NotoSansCJK-OFL.txt" "$BASE/LICENSE"
ls -la "$DIR"
