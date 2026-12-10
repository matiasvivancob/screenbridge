#!/bin/sh
# Builds tools/vtbench/vtbench. Needs Xcode Command Line Tools. Run on the Mac: sh tools/vtbench/build.sh
set -e
cd "$(dirname "$0")"
swiftc -O -swift-version 5 -target "$(uname -m)-apple-macos13.0" main.swift -o vtbench
echo "built $(pwd)/vtbench"
