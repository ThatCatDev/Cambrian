#!/bin/sh
# Builds the Chromium engine and lays it out the way Chromium needs.
#
#     engines/chromium/bundle.sh [--release]
#
# On macOS the result is target/<profile>/browser-chromium.app: an app bundle
# with the engine, Chromium's framework, and one small app for each kind of
# process Chromium starts. On Linux and Windows it is a directory,
# target/<profile>/chromium, with the engine beside Chromium's files. The
# last line printed is the program the shell starts.
#
# The first build downloads Chromium (several hundred MB) to $CEF_PATH, by
# default ~/.local/share/cef, and needs cmake and ninja. On Windows run it
# with Git Bash, which comes with Git.
set -eu

cd "$(dirname "$0")"
export CEF_PATH="${CEF_PATH:-$HOME/.local/share/cef}"

# "$@" is what goes on to Cargo: `--release` or nothing.
if [ "${1:-}" = "--release" ]; then
    profile=release
else
    profile=debug
    set --
fi

built="${CARGO_TARGET_DIR:-target}/$profile"

# The newest of the directories under $CEF_PATH that hold the file or
# directory $1: Chromium is found under the version the bindings were built
# for.
chromium_with() {
    found=$(find "$CEF_PATH" -maxdepth 3 -name "$1" | sort | tail -1)
    if [ -z "$found" ]; then
        echo "bundle.sh: no $1 under $CEF_PATH" >&2
        exit 1
    fi
    dirname "$found"
}

# Lays out Chromium's files in $app, for the systems where they sit beside
# the engine. They are linked where possible: they come to over a gigabyte.
chromium_beside() { # <directory of Chromium's files>
    rm -rf "$app"
    mkdir -p "$app/locales"
    for file in "$1"/* "$1"/locales/*; do
        name=${file#"$1/"}
        case "$name" in
            CMakeLists.txt | archive.json | *.lib | bootstrap*.exe) continue ;;
        esac
        if [ -f "$file" ]; then
            ln -f "$file" "$app/$name" 2>/dev/null || cp "$file" "$app/$name"
        fi
    done
}

case "$(uname -s)" in
    Linux)
        cargo build "$@"
        app="$built/chromium"
        source=$(chromium_with libcef.so)
        chromium_beside "$source"
        cp "$built/browser-chromium" "$app/"
        if [ "$profile" = release ]; then
            # The names of Chromium's functions are most of its size.
            strip -o "$app/stripped" "$app/libcef.so"
            mv -f "$app/stripped" "$app/libcef.so"
        fi
        echo "$app/browser-chromium"
        exit
        ;;
    MINGW* | MSYS*)
        # The engine is a library there, which Chromium's launcher loads by
        # the launcher's own name (see `RunWinMain` in src/lib.rs).
        cargo rustc "$@" --lib --crate-type cdylib
        app="$built/chromium"
        source=$(chromium_with libcef.dll)
        chromium_beside "$source"
        cp "$built/engine_chromium.dll" "$app/browser-chromium.dll"
        cp "$source/bootstrap.exe" "$app/browser-chromium.exe"
        echo "$app/browser-chromium.exe"
        exit
        ;;
esac

cargo build "$@"
app="$built/browser-chromium.app"
framework="Chromium Embedded Framework.framework"
source=$(chromium_with "$framework")/$framework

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
