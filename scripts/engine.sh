#!/bin/bash
# Builds the vendored libghostty-vt from its sources, for Linux, Windows and macOS, on Linux.
#
# Needs git and Zig 0.17.1 (`pip install ziglang==0.17.1` has it): ZIG=/path/to/zig scripts/engine.sh
# Everything comes from GitHub and is pinned: Ghostty by its commit, what it needs by the hashes that
# Ghostty itself gives.
set -euo pipefail

version=1.1.0
commit=58deb5fb92503433c9da25047f9e7932b0ef1a2c
zig=${ZIG:-zig}
out=$(cd "$(dirname "$0")/.." && pwd)/vendor/ghostty-vt
# Always the same place, because its name can end up in the result.
work=/tmp/lux-engine

test "$("$zig" version)" = 0.17.1 || { echo "Needs Zig 0.17.1" >&2; exit 1; }
rm -rf "$work"
mkdir -p "$work/deps"
cp -r "$(dirname "$(readlink -f "$(command -v "$zig")")")" "$work/zig"
zig=$work/zig/zig
export ZIG_GLOBAL_CACHE_DIR=$work/cache

checkout() { # folder, repository, commit
    git init -q "$1"
    git -C "$1" fetch -q --depth 1 "https://github.com/$2" "$3"
    git -C "$1" checkout -q FETCH_HEAD
    test "$(git -C "$1" rev-parse HEAD)" = "$3"
}
package() { # repository, commit, hash
    checkout "$work/git" "$1" "$2"
    git -C "$work/git" archive --prefix=package/ -o "$work/package.tar.gz" HEAD
    test "$(cd "$work" && "$zig" fetch "$work/package.tar.gz")" = "$3" || { echo "$1 is not what it should be" >&2; exit 1; }
    mkdir "$work/deps/$3"
    tar -xzf "$ZIG_GLOBAL_CACHE_DIR/p/$3.tar.gz" -C "$work/deps/$3" --strip-components=2
    rm -rf "$work/git" "$work/package.tar.gz"
}

checkout "$work/ghostty" ghostty-org/ghostty "$commit"
package google/highway 66486a10623fa0d72fe91260f96c892e41aceb06 N-V-__8AAGmZhABbsPJLfbqrh6JTHsXhY6qCaLAQyx25e0XE
package jacobsandlund/uucode 1fb73433bba5d93366c57f23ff2e9d7939746500 uucode-0.2.0-ZZjBPm6FVgBcY-79AHV8ckQj86z0JwOyVyj89VeZrEiv
package ziglang/translate-c 02ff0c523fb92a38939b04d0145c4a9602a74d56 translate_c-2.0.0-Q_BUWltOBwBYABF84EUL208pIFeUIwbBs29FmVBaafN5
package Vexu/arocc d0c8c4d9c55daa7ef6e40cf0f630a5b5e900989b aro-0.0.0-JSD1QtuBNwCASyBtNF3pqTl_W3oAJQGEVyFAtrBSE_Pa
package google/wuffs-mirror-release-c 7411f488fe2e2c205c3d3b3d28638b7356522930 N-V-__8AAP5JWgCGP_AD0teWpa4krRvE9VPZzvviGdbmN4jI

cd "$work/ghostty"
# The C++ parts keep notes for debuggers, with random names in them, unless told not to as well.
sed -i 's/^\( *\)\.link_libc = true,$/&\n\1.strip = true,/' pkg/highway/build.zig pkg/simdutf/build.zig
for target in x86_64-linux-gnu x86_64-windows-gnu aarch64-macos x86_64-macos; do
    # ReleaseSafe: when a server finds a mistake in the engine, Lux ends. It never goes on with broken memory.
    "$zig" build -Demit-lib-vt -Dlib-version-string=$version --system "$work/deps" --prefix "$work/$target" \
        -Dtarget=$target -Dcpu=baseline -Doptimize=ReleaseSafe -Dstrip=true
done
mkdir -p "$out"/{x86_64-linux,x86_64-windows,aarch64-macos,x86_64-macos}
cp "$work/x86_64-linux-gnu/lib/libghostty-vt.a" "$out/x86_64-linux/libghostty-vt.a"
cp "$work/x86_64-windows-gnu/lib/ghostty-vt-static.lib" "$out/x86_64-windows/libghostty-vt.a"
for target in aarch64-macos x86_64-macos; do
    cp "$work/$target/lib/libghostty-vt.a" "$out/$target/libghostty-vt.a"
done
rm -rf "$out/include/ghostty"
cp -r include/ghostty "$out/include/ghostty"
cp LICENSE "$out/LICENSE"
cd "$out" && sha256sum *-*/libghostty-vt.a | tee SHA256SUMS
