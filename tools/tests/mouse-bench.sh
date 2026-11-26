#!/bin/sh
# Pure percentile checks; never starts ScreenBridge or writes preferences.
set -eu
cd "$(dirname "$0")/../.."
check_dir=$(mktemp -d)
trap 'rm -rf "$check_dir"' EXIT
cat mac/Sources/KVM/MouseBench.swift > "$check_dir/main.swift"
cat >> "$check_dir/main.swift" <<'SWIFT'
func log(_ message: String) {}
assert(MouseBench.percentile([], 0.95) == 0)
assert(MouseBench.percentile([2], 0.95) == 2)
assert(MouseBench.percentile(Array(1...100).map(Double.init), 0.5) == 50)
assert(MouseBench.percentile(Array(1...100).map(Double.init), 0.95) == 95)
print("mouse percentile checks passed")
SWIFT
swift -module-cache-path "$check_dir/cache" "$check_dir/main.swift"
