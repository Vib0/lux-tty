#!/bin/bash
# Compares two folders with the engine, such as the one in vendor/ and one that scripts/engine.sh has just built:
# scripts/engine-same.sh <folder> <other folder>
#
# Needs LLVM's objcopy: OBJCOPY=/path/to/llvm-objcopy. Two things are not the same in every build and don't count:
# - The names of some folders of Zig's cache, which are others on another computer.
# - The numbers Zig gives nameless data, such as __anon_268440009. Their upper bits say which of its threads was at
#   work. Tables of names are sorted, so objcopy writes them again after the numbers are cut to the lower bits.
set -euo pipefail
shopt -s inherit_errexit
export LC_ALL=C

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

plain() { # library, result
    grep -aoE '[A-Za-z0-9_.]*__anon_[0-9]+' "$1" | sort -u |
        awk '{ match($0, /[0-9]+$/); n = substr($0, RSTART) + 0
               if (n >= 2 ^ 20) print $0, substr($0, 1, RSTART - 1) n % 2 ^ 20 }' >"$work/names"
    local sections=()
    while read -r name short; do
        sections+=(--rename-section "$name=$short")
    done < <(grep '^\.rodata\|^\.data' "$work/names" || true)
    "${OBJCOPY:-llvm-objcopy}" --redefine-syms="$work/names" "${sections[@]}" "$1" "$work/library"
    sed -E 's#(zig-cache/o/)[0-9a-f]{32}#\1#g' "$work/library" >"$2"
}

for side in one other; do
    # The sums are of the libraries as they are, so they are checked, not compared.
    (cd "$1" && sha256sum --check --quiet SHA256SUMS)
    cp -r "$1" "$work/$side"
    rm "$work/$side/SHA256SUMS"
    find "$1" -name '*.a' -printf '%P\n' | while read -r library; do
        plain "$1/$library" "$work/$side/$library"
    done
    shift
done
(cd "$work" && diff -r one other) || { echo "The engines are not the same" >&2; exit 1; }
echo "The engines are the same:"
cd "$work/one" && sha256sum -- */*.a
