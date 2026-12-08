#!/bin/sh
# libass for the TV (armv7, glibc 2.28, like the app): FreeType and HarfBuzz built static into
# build/libass/libass.so, with FriBidi beside it as libfribidi.so.0 (LGPL: kept a library of its own, so it can be
# swapped). The IPK carries both in lib/; the app opens libass at run time, which finds FriBidi beside it.
#
# Needs git, meson, ninja and zig (ZIG names the command, default "python3 -m ziglang", which `pip install
# ziglang` gives). Sources are pinned releases, cloned into build/libass/src once.
set -e
cd "$(dirname "$0")/.."
ROOT=$(pwd)
OUT=$ROOT/build/libass
SRC=$OUT/src
PREFIX=$OUT/prefix
ZIG=${ZIG:-python3 -m ziglang}
TARGET=arm-linux-gnueabi.2.28
CPU=generic+v7a
mkdir -p "$SRC" "$PREFIX" "$OUT/bin"

fetch() { # repo tag
	dir=$SRC/$(basename "$1")
	[ -d "$dir" ] || git clone -q --depth 1 -b "$2" "https://github.com/$1" "$dir"
}
fetch freetype/freetype VER-2-13-3
fetch fribidi/fribidi v1.0.16
fetch harfbuzz/harfbuzz 10.1.0
fetch libass/libass 0.17.3

# the compilers meson sees: zig, aimed at the TV
cat > "$OUT/bin/cc" <<EOF
#!/bin/sh
exec $ZIG cc -target $TARGET -mcpu=$CPU "\$@"
EOF
cat > "$OUT/bin/c++" <<EOF
#!/bin/sh
exec $ZIG c++ -target $TARGET -mcpu=$CPU "\$@"
EOF
cat > "$OUT/bin/ar" <<EOF
#!/bin/sh
exec $ZIG ar "\$@"
EOF
cat > "$OUT/bin/ranlib" <<EOF
#!/bin/sh
exec $ZIG ranlib "\$@"
EOF
chmod +x "$OUT/bin/"*
cat > "$OUT/cross.ini" <<EOF
[binaries]
c = '$OUT/bin/cc'
cpp = '$OUT/bin/c++'
ar = '$OUT/bin/ar'
ranlib = '$OUT/bin/ranlib'
pkg-config = 'pkg-config'

[properties]
pkg_config_libdir = '$PREFIX/lib/pkgconfig'

[host_machine]
system = 'linux'
cpu_family = 'arm'
cpu = 'armv7'
endian = 'little'
EOF

build() { # name, then meson options
	name=$1
	shift
	echo "== $name"
	rm -rf "$OUT/build-$name"
	meson setup "$OUT/build-$name" "$SRC/$name" --cross-file "$OUT/cross.ini" --prefix "$PREFIX" --libdir lib \
		--buildtype release -Db_staticpic=true --wrap-mode nodownload "$@" >"$OUT/$name.log" 2>&1 || { tail -30 "$OUT/$name.log"; exit 1; }
	ninja -C "$OUT/build-$name" install >>"$OUT/$name.log" 2>&1 || { tail -30 "$OUT/$name.log"; exit 1; }
}

export PKG_CONFIG_PATH= PKG_CONFIG_LIBDIR=$PREFIX/lib/pkgconfig
build freetype --default-library static -Dharfbuzz=disabled -Dpng=disabled -Dzlib=disabled -Dbrotli=disabled -Dbzip2=disabled
build fribidi --default-library shared -Dc_link_args=-s -Ddocs=false -Dtests=false -Dbin=false
build harfbuzz --default-library static -Dfreetype=enabled -Dglib=disabled -Dgobject=disabled -Dcairo=disabled -Dicu=disabled \
	-Dtests=disabled -Ddocs=disabled -Dutilities=disabled -Dintrospection=disabled -Dchafa=disabled
build libass --default-library shared '-Dc_link_args=-s -Wl,-rpath,$ORIGIN' -Dfontconfig=disabled -Dasm=disabled -Dlibunibreak=disabled -Drequire-system-font-provider=false

cp -L "$PREFIX/lib/libass.so" "$OUT/libass.so"
cp -L "$PREFIX/lib/libfribidi.so.0" "$OUT/libfribidi.so.0"
echo "build/libass: $(du -ch "$OUT/libass.so" "$OUT/libfribidi.so.0" | tail -1 | cut -f1)"
