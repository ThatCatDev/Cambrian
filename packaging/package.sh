#!/usr/bin/env bash
# Builds the browser for release on this system, and packs what people
# download into dist/.
#
#     packaging/package.sh [version]
#
# Linux:   cambrian-linux-x86_64.tar.gz and cambrian-linux-x86_64.deb
# Windows: cambrian-windows-x86_64.zip (run this in Git Bash)
# macOS:   cambrian-macos-arm64.zip, with Cambrian.app
#
# The version, such as v0.3.0, is what `cambrian --version` prints. What the
# build needs is in docs/building.md.
set -euo pipefail
cd "$(dirname "$0")/.."

export CAMBRIAN_VERSION="${1:-}"
number="${CAMBRIAN_VERSION#v}"
number="${number:-0.0}"

cargo build --release --locked -p shell --bin browser --bin browser-app
engine=$(engines/chromium/bundle.sh --release | tail -n 1)
# A path on Windows can begin with a drive.
case "$engine" in /* | [A-Za-z]:*) ;; *) engine="engines/chromium/$engine" ;; esac
built="${CARGO_TARGET_DIR:-target}/release"

rm -rf dist
mkdir -p dist
stage=$(mktemp -d)
trap 'rm -rf "${stage:?}"' EXIT

linux() {
    local app="$stage/cambrian" package="$stage/package" depends size
    mkdir "$app"
    cp -R "$(dirname "$engine")" "$app/chromium"
    strip -o "$app/cambrian" "$built/browser"
    strip -o "$app/browser-app" "$built/browser-app"
    strip "$app/chromium/browser-chromium"
    cp LICENSE packaging/linux/README packaging/linux/cambrian.desktop "$app/"
    cp crates/shell/assets/icon.png "$app/cambrian.png"
    tar -C "$stage" -czf dist/cambrian-linux-x86_64.tar.gz cambrian

    mkdir -p "$package"/{DEBIAN,opt,usr/bin,usr/share/applications,usr/share/doc/cambrian} \
        "$package/usr/share/icons/hicolor/512x512/apps"
    mv "$app" "$package/opt/cambrian"
    app="$package/opt/cambrian"
    rm "$app/README"
    mv "$app/cambrian.desktop" "$package/usr/share/applications/"
    mv "$app/cambrian.png" "$package/usr/share/icons/hicolor/512x512/apps/"
    mv "$app/LICENSE" "$package/usr/share/doc/cambrian/copyright"
    ln -s /opt/cambrian/cambrian "$package/usr/bin/cambrian"
    # Chromium's own way into its sandbox where the system keeps user
    # namespaces from programs, as Ubuntu does.
    chmod 4755 "$app/chromium/chrome-sandbox"

    # The libraries the programs are linked to, in Debian's names. The tool
    # that finds them wants to run beside a package's source.
    mkdir -p "$stage/source/debian"
    echo 'Source: cambrian' > "$stage/source/debian/control"
    depends=$(cd "$stage/source" && dpkg-shlibdeps -O --ignore-missing-info \
        -l"$app/chromium" "$app/cambrian" "$app/browser-app" \
        "$app/chromium/browser-chromium" "$app/chromium/libcef.so" |
        sed -n 's/^shlibs:Depends=//p')
    size=$(du -sk "$package" | cut -f1)
    # These two are looked for when the browser starts, so no program names them.
    cat > "$package/DEBIAN/control" <<CONTROL
Package: cambrian
Version: $number
Architecture: amd64
Maintainer: Cambrian contributors <noreply@github.com>
Section: web
Priority: optional
Installed-Size: $size
Depends: $depends, libfontconfig1, libvulkan1
Recommends: mesa-vulkan-drivers
Homepage: https://github.com/${GITHUB_REPOSITORY:-ThatCatDev/Cambrian}
Description: Web browser that also runs WebAssembly apps
 Shows the web with Chromium, and runs apps and documents written for its own
 platform in confined processes.
CONTROL
    dpkg-deb --root-owner-group -Zxz --build "$package" dist/cambrian-linux-x86_64.deb
}

windows() {
    local app="$stage/cambrian"
    mkdir "$app"
    cp -R "$(dirname "$engine")" "$app/chromium"
    cp "$built/browser.exe" "$app/cambrian.exe"
    cp "$built/browser-app.exe" LICENSE "$app/"
    # Windows' own tar, which writes zip files.
    "$(cygpath "$SYSTEMROOT")/System32/tar.exe" -a -c \
        -f "$(cygpath -w "$PWD/dist/cambrian-windows-x86_64.zip")" \
        -C "$(cygpath -w "$stage")" cambrian
}

macos() {
    local app="$stage/Cambrian.app" icons="$stage/cambrian.iconset" size
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"
    # `$engine` is the program within the engine's own app bundle.
    ditto "${engine%/Contents/MacOS/*}" "$app/Contents/MacOS/browser-chromium.app"
    cp "$built/browser" "$app/Contents/MacOS/cambrian"
    cp "$built/browser-app" "$app/Contents/MacOS/"
    cp LICENSE "$app/Contents/Resources/"
    for size in 16 32 128 256; do
        sips -z $size $size crates/shell/assets/icon.png \
            --out "$icons/icon_${size}x$size.png" > /dev/null
        sips -z $((size * 2)) $((size * 2)) crates/shell/assets/icon.png \
            --out "$icons/icon_${size}x$size@2x.png" > /dev/null
    done
    iconutil -c icns -o "$app/Contents/Resources/cambrian.icns" "$icons"
    sed "s/@VERSION@/$number/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
    # A signature that names nobody: a Mac with Apple silicon runs no program
    # without one. Each program within is signed before what holds it.
    find "$app" -depth \( -name '*.app' -o -name '*.framework' -o -name '*.dylib' \
        -o -name browser-app \) -exec codesign --force --sign - {} \;
    codesign --verify --deep --strict "$app"
    ditto -c -k --keepParent "$app" dist/cambrian-macos-arm64.zip
}

case "$(uname -s)" in
    Linux) linux ;;
    Darwin) macos ;;
    MINGW* | MSYS*) windows ;;
    *)
        echo "package.sh: no package is made for $(uname -s)" >&2
        exit 1
        ;;
esac
ls -l dist
