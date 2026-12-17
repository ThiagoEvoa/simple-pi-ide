#!/bin/bash
# Package an already-built, self-contained macOS executable. No Developer ID needed.
set -euo pipefail

if [[ $# -ne 4 ]]; then
  echo "Usage: $0 <binary> <output-directory> <build-number> <app-version>" >&2
  exit 2
fi
binary="$1"
out="$2"
build_number="$3"
version="$4"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'App version must be X.Y.Z.' >&2; exit 1; }
[[ "$(uname -s)" == Darwin ]] || { echo 'macOS is required.' >&2; exit 1; }
[[ -f "$binary" && -x "$binary" ]] || { echo "Missing executable: $binary" >&2; exit 1; }
[[ "$build_number" =~ ^[0-9]+$ ]] || { echo 'Build number must be numeric.' >&2; exit 1; }
# Do not recursively delete an arbitrary caller-supplied output directory.
mkdir -p "$out"
out="$(cd "$out" && pwd)"
app="$out/Simple Pi IDE.app"
[[ ! -e "$app" ]] || { echo "Already exists: $app" >&2; exit 1; }

# The bundle icon is a required asset checked in next to this script's
# repository (assets/AppIcon.icns, generated from assets/app-icon.png).
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
icon="$script_dir/assets/AppIcon.icns"
[[ -f "$icon" ]] || { echo "Missing icon: $icon" >&2; exit 1; }

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/simple-pi-ide-bin"
cp "$icon" "$app/Contents/Resources/AppIcon.icns"
# Finder does not inherit the terminal's PATH. Read the user's zsh login
# configuration (e.g. Homebrew/nvm in .zprofile), then replace the launcher.
cat > "$app/Contents/MacOS/simple-pi-ide" <<'LAUNCHER'
#!/bin/zsh -l
exec "${0:A:h}/simple-pi-ide-bin" "$@"
LAUNCHER
chmod 755 "$app/Contents/MacOS/"*
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>simple-pi-ide</string>
  <key>CFBundleIdentifier</key><string>com.thiagoevoa.simple-pi-ide</string>
  <key>CFBundleName</key><string>Simple Pi IDE</string>
  <key>CFBundleDisplayName</key><string>Simple Pi IDE</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$build_number</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
# Ad-hoc signing ensures bundle integrity, but does NOT establish Developer ID
# trust or bypass Gatekeeper. Sign the nested Mach-O before the outer bundle.
codesign --force --sign - "$app/Contents/MacOS/simple-pi-ide-bin"
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
cat > "$stage/READ ME.txt" <<'NOTES'
Simple Pi IDE — macOS 12 or later, Apple Silicon

Drag Simple Pi IDE.app to Applications before launching.
This community build is ad-hoc signed, NOT Developer ID signed or notarized.
After attempting to open it, use System Settings > Privacy & Security > Open
Anyway if macOS blocks it. Only proceed if you trust the download source.

Install Pi separately and configure its provider before using the app:
https://github.com/ThiagoEvoa/simple-pi-ide#install
Pi, Node.js and Git must be available to a zsh login shell. See the README
if the app cannot find Pi when launched from Finder.
NOTES
hdiutil create -volname 'Simple Pi IDE' -srcfolder "$stage" -ov -format UDZO \
  "$out/Simple-Pi-IDE-apple-silicon.dmg"
hdiutil verify "$out/Simple-Pi-IDE-apple-silicon.dmg"
(cd "$out" && shasum -a 256 Simple-Pi-IDE-apple-silicon.dmg > SHA256SUMS.txt)
