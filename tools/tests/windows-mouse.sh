#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
printf '%s\n' 'struct Pointer { struct Profile { var linear: Bool; var accel: Double; var speed: Double } }' > "$d/main.swift"
sed '/^func applyWindowsMouse/,$d' mac/Sources/KVM/WindowsMouse.swift >> "$d/main.swift"
cat >> "$d/main.swift" <<'SWIFT'
let x = [0.0, 1, 2, 3, 4]
func p(_ speed: Int, _ raw: Bool = true) -> WindowsMouse { WindowsMouse(speed: speed, precision: false, x: x, y: x, raw: raw, gain: 1) }
assert(pointerProfile(fromWindows: p(10))!.gain == 1)
assert(pointerProfile(fromWindows: p(20))!.gain == 3.5)
assert(pointerProfile(fromWindows: p(1))!.gain == 1/32)
assert(pointerProfile(fromWindows: p(20, false))!.gain == 1)
assert(pointerProfile(fromWindows: p(0)) == nil)
print("mapping checks passed")
SWIFT
swift -module-cache-path "$d/cache" "$d/main.swift"
