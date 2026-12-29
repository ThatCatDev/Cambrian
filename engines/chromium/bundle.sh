#!/bin/sh
# Builds the Chromium engine and lays it out the way Chromium needs on
# macOS: an app bundle holding the engine, Chromium's framework, and one
# small app for each kind of process Chromium starts.
#
#     engines/chromium/bundle.sh [--release]
#
# The result is target/<profile>/browser-chromium.app, whose program the
# shell starts. The first build downloads Chromium (several hundred MB) to
# $CEF_PATH, by default ~/.local/share/cef, and needs cmake and ninja.
set -eu

cd "$(dirname "$0")"
export CEF_PATH="${CEF_PATH:-$HOME/.local/share/cef}"

profile=debug
if [ "${1:-}" = "--release" ]; then
    profile=release
    cargo build --release
else
    cargo build
fi

built="target/$profile"
app="$built/browser-chromium.app"
framework="Chromium Embedded Framework.framework"
# Chromium is found under the version the bindings were built for.
source=$(find "$CEF_PATH" -maxdepth 3 -type d -name "$framework" | sort | tail -1)
if [ -z "$source" ]; then
    echo "bundle.sh: no $framework under $CEF_PATH" >&2
    exit 1
fi

plist() { # <file> <program name> <bundle identifier>
    cat > "$1" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>$2</string>
    <key>CFBundleDisplayName</key><string>$2</string>
    <key>CFBundleExecutable</key><string>$2</string>
    <key>CFBundleIdentifier</key><string>$3</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>0.0.1</string>
    <key>CFBundleShortVersionString</key><string>0.0.1</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>LSUIElement</key><string>1</string>
    <key>LSEnvironment</key><dict><key>MallocNanoZone</key><string>0</string></dict>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
    <key>NSCameraUsageDescription</key><string>A web page asked to use the camera.</string>
    <key>NSMicrophoneUsageDescription</key><string>A web page asked to use the microphone.</string>
</dict>
</plist>
PLIST
}

mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/Resources"
# A program is put in place as a new file, never written over the old one:
# macOS remembers the signature of a file it has run, and kills a program
# whose contents changed under that memory.
place() { # <from> <to>
    rm -f "$2"
    cp "$1" "$2"
}

place "$built/browser-chromium" "$app/Contents/MacOS/browser-chromium"
plist "$app/Contents/Info.plist" browser-chromium dev.browser.chromium

# The framework is large and does not change between builds: copied once,
# as a clone where the file system can.
if [ ! -d "$app/Contents/Frameworks/$framework" ]; then
    cp -Rc "$source" "$app/Contents/Frameworks/" 2>/dev/null ||
        cp -R "$source" "$app/Contents/Frameworks/"
fi

for kind in "" " (GPU)" " (Renderer)" " (Plugin)" " (Alerts)"; do
    name="browser-chromium Helper$kind"
    helper="$app/Contents/Frameworks/$name.app"
    mkdir -p "$helper/Contents/MacOS"
    place "$built/browser-chromium-helper" "$helper/Contents/MacOS/$name"
    plist "$helper/Contents/Info.plist" "$name" dev.browser.chromium.helper
done

echo "$app/Contents/MacOS/browser-chromium"
