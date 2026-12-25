#!/bin/bash
# Builds, tests and tries Lux on a Mac: scripts/mac-build.sh
#
# It needs Apple's command line tools (xcode-select --install), and no account anywhere. Everything it fetches
# and makes, Rust included, goes into `target`, unless there is a Rust already. It doesn't touch the keyboard,
# the mouse, or an installed Lux and its settings.
set -euo pipefail
cd "$(dirname "$0")/.."
out=$PWD/target/mac
mkdir -p "$out/pictures"
say() { printf '\n== %s\n' "$*"; }

say "This Mac"
test "$(uname -s)" = Darwin || { echo "This runs on a Mac"; exit 1; }
sw_vers
uname -m
sysctl -n machdep.cpu.brand_string
xcode-select -p || { echo "Run xcode-select --install first"; exit 1; }
xcrun --show-sdk-version
clang --version
df -h . | tail -n 1

if ! command -v rustup >/dev/null; then
    say "Rust, in $PWD/target/rust"
    export RUSTUP_HOME=$PWD/target/rust/rustup CARGO_HOME=$PWD/target/rust/cargo
    export PATH=$CARGO_HOME/bin:$PATH
    test -x "$CARGO_HOME/bin/rustup" ||
        curl --proto '=https' --tlsv1.2 -fsS https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none
fi
rustup toolchain install
cargo --version

export MACOSX_DEPLOYMENT_TARGET=13.0
case $(uname -m) in
    arm64) name=Lux-mac-apple-silicon ;;
    *) name=Lux-mac-intel ;;
esac

say "The engine for the terminal"
(cd vendor/ghostty-vt && shasum -a 256 -c SHA256SUMS)

say "Lux"
cargo build --release --locked -p tty-app

say "Lux.app and $name.dmg"
scripts/mac-package.sh target/release/tty-app "$out" "$name"

say "Starting it"
HANDS_OFF=1 scripts/mac-try.sh "$out/$name.dmg" "$out/pictures"

say "Tests"
failed=
cargo test --workspace --exclude tty-ssh --locked --no-fail-fast || failed="$failed most"
cargo test -p tty-ssh --lib --locked || failed="$failed ssh"
# The tests with an SSH server start one that signs in to your own account, so they are left out here.

say "Pictures drawn without a window"
for scene in work together; do
    cargo run --locked --features demo -p tty-app -- --scene "$scene" --snap "$out/pictures/$scene.png" --size 1180x760 --scale 2 ||
        failed="$failed picture-$scene"
done

say "Done: $out"
ls -l "$out" "$out/pictures"
test -z "$failed" || { echo "Failed:$failed"; exit 1; }
