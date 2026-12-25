#!/bin/bash
# Tries a finished Lux on a Mac that nobody uses: mac-try.sh <dmg> <folder for the pictures>
#
# It opens Lux from the .dmg with an empty folder for its settings, looks for the window, and types a
# command into a new terminal. Made for GitHub's machines, where programs may type and take pictures. With
# HANDS_OFF=1, for a Mac that someone uses, it types nothing and takes pictures of Lux's window only.
set -euo pipefail
dmg=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)

work=$(mktemp -d)
hdiutil attach -nobrowse -readonly -mountpoint "$work/disk" "$dmg"
cp -R "$work/disk/Lux.app" "$work/Lux.app"
hdiutil detach "$work/disk"
codesign --verify --strict "$work/Lux.app"

mkdir "$work/config"
TTY_CONFIG_DIR=$work/config "$work/Lux.app/Contents/MacOS/Lux" >"$out/lux.log" 2>&1 &
lux=$!
trap 'kill $lux 2>/dev/null || true' EXIT

runs() {
    kill -0 "$lux" 2>/dev/null || { echo "Lux has ended:"; cat "$out/lux.log"; exit 1; }
}

# Prints the number and the size of Lux's window, or nothing.
cat >"$work/window.swift" <<'END'
import CoreGraphics
let pid = Int(CommandLine.arguments[1])!
let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for window in all where window[kCGWindowOwnerPID as String] as? Int == pid {
    let bounds = window[kCGWindowBounds as String] as? [String: Double] ?? [:]
    let number = window[kCGWindowNumber as String] as? Int ?? 0
    let (width, height) = (bounds["Width"] ?? 0, bounds["Height"] ?? 0)
    if width > 500 && height > 300 {
        print("\(number) \(Int(width))x\(Int(height))")
        break
    }
}
END
swiftc -o "$work/window" "$work/window.swift"
seen=
for _ in $(seq 30); do
    runs
    seen=$("$work/window" "$lux")
    test -z "$seen" || break
    sleep 1
done
if test -z "$seen"; then
    echo "No window after 30 seconds"
    test -n "${HANDS_OFF:-}" || screencapture -x "$out/no-window.png"
    exit 1
fi
echo "The window is there: ${seen#* }"
! grep "GPU setup failed" "$out/lux.log" || echo "::warning::Lux draws without the graphics card here"
sleep 5
if test -n "${HANDS_OFF:-}"; then
    screencapture -x -l "${seen% *}" "$out/start.png" || echo "No picture: that needs the permission for screen recording"
    runs
    exit
fi
screencapture -x "$out/start.png"

# Cmd+T, and a command that leaves a file: shortcuts, a shell and the keyboard, all in one.
typing() {
    osascript -e "tell application \"System Events\"" \
        -e "set frontmost of (first process whose unix id is $lux) to true" -e "delay 1" \
        -e "$1" -e "end tell"
}
if typing 'keystroke "t" using command down'; then
    sleep 5
    typing "keystroke \"sw_vers; uname -m; locale | head -n 2; touch $work/typed\""
    typing 'key code 36'
    sleep 3
    screencapture -x "$out/terminal.png"
    test -e "$work/typed" || { echo "What was typed did not reach the shell"; exit 1; }
    echo "A terminal opens and takes a command"
else
    echo "::warning::This machine lets nothing type, so no terminal was tried"
fi
runs
sleep 10
runs
