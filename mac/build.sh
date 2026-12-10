#!/bin/sh
# Builds build/ScreenBridge.app (ad-hoc signed) and build/ScreenBridge-<version>.dmg and -mac.zip.
# Needs Xcode Command Line Tools. Run on a Mac: sh mac/build.sh
#
# AV1 (SVT-AV1) and VP9 (libvpx) are optional: if Homebrew's libraries are present (brew install svt-av1 libvpx)
# they are compiled into the Apple Silicon slice and bundled into the app; otherwise the app builds with H.264/HEVC only.
set -e
cd "$(dirname "$0")"
DEV=${DEV:-0}
for arg in "$@"; do [ "$arg" = "--dev" ] && DEV=1; done
# The updater (Sources/Updater.swift) passes the release it is building; a hand build is VERSION + "-dev".
VERSION=${SB_RELEASE_VERSION:-$(tr -d '[:space:]' < ../VERSION)-dev}
APP=build/ScreenBridge.app
BREW=/opt/homebrew
# Karabiner VirtualHIDDevice client headers for the input helper, pinned to the driver release in use (1.8.0).
KDK=.deps/kdk
KDK_REV=ac836ed
if [ ! -d "$KDK" ]; then
  git clone --quiet https://github.com/pqrs-org/Karabiner-DriverKit-VirtualHIDDevice.git "$KDK"
  git -C "$KDK" checkout --quiet "$KDK_REV"
fi
# Apple Development identity if there is one (stable permissions and an approvable helper), else ad-hoc.
SIGN=${SIGN:-$(security find-identity -v -p codesigning 2>/dev/null | sed -n 's/.*"\(Apple Development:[^"]*\)".*/\1/p' | head -1)}
SIGN=${SIGN:--}
rm -rf build
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Frameworks" "$APP/Contents/Resources" "$APP/Contents/Library/LaunchDaemons" build/obj

SVT_LIB=$(ls "$BREW"/lib/libSvtAv1Enc.*.dylib 2>/dev/null | grep -E 'libSvtAv1Enc\.[0-9]+\.dylib$' | head -1 || true)
VPX_LIB=$(ls "$BREW"/lib/libvpx.*.dylib 2>/dev/null | grep -E 'libvpx\.[0-9]+\.dylib$' | head -1 || true)
SOFT=0
if [ -n "$SVT_LIB" ] && [ -n "$VPX_LIB" ] && [ -f "$BREW/include/svt-av1/EbSvtAv1Enc.h" ] && [ -f "$BREW/include/vpx/vpx_encoder.h" ]; then
  SOFT=1
fi

ARCHS="arm64 x86_64"
[ "$DEV" = 1 ] && ARCHS=$(uname -m)
for ARCH in $ARCHS; do
  DEFS=""; LINK=""
  if [ "$ARCH" = arm64 ] && [ "$SOFT" = 1 ]; then
    DEFS="-DSB_HAVE_SOFTENC -I$BREW/include -DSB_SVT_LIB=\"$(basename "$SVT_LIB")\" -DSB_VPX_LIB=\"$(basename "$VPX_LIB")\""
    # No -l flags: the libraries are dlopen()ed from Contents/Frameworks, so the app still launches where they cannot load.
    LINK="-Xlinker -rpath -Xlinker @executable_path/../Frameworks"
  fi
  clang -c -O2 -mmacosx-version-min=13.0 -arch "$ARCH" $DEFS Sources/softenc.c -o "build/obj/softenc-$ARCH.o"
  swiftc -O -target "$ARCH-apple-macos13.0" -import-objc-header Sources/Bridge.h \
    $(find Sources -name '*.swift') "build/obj/softenc-$ARCH.o" $LINK -o "build/obj/ScreenBridge-$ARCH"
done
if [ "$DEV" = 1 ]; then
  cp "build/obj/ScreenBridge-$ARCHS" "$APP/Contents/MacOS/ScreenBridge"
else
  lipo -create build/obj/ScreenBridge-arm64 build/obj/ScreenBridge-x86_64 -output "$APP/Contents/MacOS/ScreenBridge"
fi

# Root input helper (Karabiner virtual HID), registered by the app with SMAppService.
clang++ -std=c++2b -O2 -mmacosx-version-min=13.0 -arch arm64 -arch x86_64 -I"$KDK/include" -I"$KDK/vendor/vendor/include" \
  HIDHelper/main.cpp -o "$APP/Contents/MacOS/screenbridge-hid" -framework IOKit -framework CoreFoundation -framework Security
cp HIDHelper/com.matiasvivancob.screenbridge.hid.plist "$APP/Contents/Library/LaunchDaemons/"

if [ "$SOFT" = 1 ]; then
  for LIB in "$SVT_LIB" "$VPX_LIB"; do
    NAME=$(basename "$LIB")
    cp -L "$LIB" "$APP/Contents/Frameworks/$NAME"
    chmod u+w "$APP/Contents/Frameworks/$NAME"
    install_name_tool -id "@rpath/$NAME" "$APP/Contents/Frameworks/$NAME" 2>/dev/null
  done
  echo "software codecs: AV1 (SVT-AV1) and VP9 (libvpx) bundled, Apple Silicon only; they load only on a macOS new enough for the bundled libraries"
else
  echo "software codecs: not built (install with: brew install svt-av1 libvpx)"
fi
sed "s/__VERSION__/$VERSION/g" Info.plist > "$APP/Contents/Info.plist"

# App icon from the shared 1024px master.
mkdir -p .deps
ICON_CACHE=.deps/AppIcon.icns
if [ "$DEV" != 1 ] || [ ! -f "$ICON_CACHE" ] || [ ../assets/icon.png -nt "$ICON_CACHE" ]; then
  ICONSET=build/AppIcon.iconset
  mkdir -p "$ICONSET"
  for S in 16 32 128 256 512; do
    sips -z $S $S ../assets/icon.png --out "$ICONSET/icon_${S}x${S}.png" >/dev/null
    sips -z $((S * 2)) $((S * 2)) ../assets/icon.png --out "$ICONSET/icon_${S}x${S}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$ICON_CACHE"
fi
cp "$ICON_CACHE" "$APP/Contents/Resources/AppIcon.icns"

# See docs/INSTALL.md for opening an ad-hoc signed build on other Macs.
for F in "$APP"/Contents/Frameworks/*.dylib; do [ -f "$F" ] && codesign --force --sign "$SIGN" "$F"; done
codesign --force --sign "$SIGN" --options runtime --identifier com.matiasvivancob.screenbridge.hid "$APP/Contents/MacOS/screenbridge-hid"
codesign --force --sign "$SIGN" "$APP"
echo "signed with: $SIGN"

if [ "$DEV" != 1 ]; then
  mkdir -p build/dmg
  cp -R "$APP" build/dmg/
  ln -s /Applications build/dmg/Applications
  hdiutil create -quiet -volname "ScreenBridge" -srcfolder build/dmg -ov -format UDZO "build/ScreenBridge-$VERSION.dmg"
  # The .app is itself portable; this zip is the same app without the disk-image step.
  ditto -c -k --keepParent "$APP" "build/ScreenBridge-$VERSION-mac.zip"
  echo "built mac/build/ScreenBridge.app, ScreenBridge-$VERSION.dmg and ScreenBridge-$VERSION-mac.zip"
else
  echo "built mac/build/ScreenBridge.app (dev: $ARCHS)"
fi
