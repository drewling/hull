#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "Usage: $0 <hull-app-binary> <output.app>" >&2
  exit 2
fi

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
binary="$1"
output_app="$2"
icon_source="$repo_root/assets/icon/Hull.icon"
plist_template="$script_dir/Info.plist"

if [[ ! -f "$binary" ]]; then
  echo "Hull executable not found: $binary" >&2
  exit 1
fi
if [[ ! -d "$icon_source" ]]; then
  echo "Icon Composer source not found: $icon_source" >&2
  exit 1
fi
if [[ ! -f "$plist_template" ]]; then
  echo "Info.plist template not found: $plist_template" >&2
  exit 1
fi
if [[ -e "$output_app" || -L "$output_app" ]]; then
  echo "Refusing to overwrite existing app bundle: $output_app" >&2
  exit 1
fi

version="$(awk '
  /^\[workspace\.package\]$/ { in_workspace_package = 1; next }
  /^\[/ { in_workspace_package = 0 }
  in_workspace_package && /^version[[:space:]]*=/ {
    gsub(/[\"]/, "", $3)
    print $3
    exit
  }
' "$repo_root/Cargo.toml")"
if [[ -z "$version" ]]; then
  echo "Could not read workspace package version" >&2
  exit 1
fi

scratch_root="${TMPDIR:-$HOME/.jcode/scratch}"
mkdir -p "$scratch_root"
build_root="$(mktemp -d "$scratch_root/hull-app-bundle.XXXXXX")"
trap 'rm -rf "$build_root"' EXIT

app_bundle="$build_root/Hull.app"
contents="$app_bundle/Contents"
resources="$contents/Resources"
info_plist="$contents/Info.plist"
partial_plist="$build_root/actool-partial.plist"
compiled_resources="$build_root/actool-output"

mkdir -p "$contents/MacOS" "$resources" "$compiled_resources"
ditto "$binary" "$contents/MacOS/hull-app"
chmod 755 "$contents/MacOS/hull-app"

# Compile the layered Icon Composer document. Do not substitute the iOS PNG exports.
xcrun actool "$icon_source" \
  --compile "$compiled_resources" \
  --platform macosx \
  --minimum-deployment-target 26.0 \
  --app-icon Hull \
  --output-partial-info-plist "$partial_plist"

for artifact in "$compiled_resources/Assets.car" "$compiled_resources/Hull.icns"; do
  if [[ ! -s "$artifact" ]]; then
    echo "actool did not produce expected bundle resource: $artifact" >&2
    exit 1
  fi
done

# Keep both modern Icon Composer assets and the legacy icon file in the bundle.
ditto "$compiled_resources/Assets.car" "$resources/Assets.car"
ditto "$compiled_resources/Hull.icns" "$resources/Hull.icns"
ditto "$icon_source" "$resources/Hull.icon"

icon_name="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIconName' "$partial_plist")"
icon_file="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIconFile' "$partial_plist")"
if [[ "$icon_name" != Hull || "$icon_file" != Hull ]]; then
  echo "Unexpected actool icon metadata: name=$icon_name file=$icon_file" >&2
  exit 1
fi

cp "$plist_template" "$info_plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $version" "$info_plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $version" "$info_plist"
/usr/libexec/PlistBuddy -c "Add :CFBundleIconName string $icon_name" "$info_plist"
/usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string $icon_file" "$info_plist"
plutil -lint "$info_plist"

bundle_identifier=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$info_plist")
if [ "$bundle_identifier" != "com.hull.desktop.app" ]; then
  echo "Unexpected bundle identifier: $bundle_identifier" >&2
  exit 1
fi
microphone_description=$(/usr/libexec/PlistBuddy -c 'Print :NSMicrophoneUsageDescription' "$info_plist")
if [ -z "$microphone_description" ]; then
  echo "Microphone usage description is missing" >&2
  exit 1
fi

"$repo_root/scripts/sign-dev" app "$app_bundle"
signature_details=$(codesign -dv --verbose=4 "$app_bundle" 2>&1)
signed_identifier=$(printf '%s\n' "$signature_details" |
  awk -F= '$1 == "Identifier" { print $2; exit }')
if [ "$signed_identifier" != "$bundle_identifier" ]; then
  echo "Signed identifier does not match Info.plist: $signed_identifier" >&2
  exit 1
fi
embedded_entitlements="$build_root/embedded-entitlements.plist"
codesign -d --entitlements :- "$app_bundle" >"$embedded_entitlements" 2>/dev/null
if [ "$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.device.audio-input' "$embedded_entitlements")" != "true" ]; then
  echo "Signed app is missing the audio-input entitlement" >&2
  exit 1
fi

mkdir -p "$(dirname "$output_app")"
ditto "$app_bundle" "$output_app"
codesign --verify --deep --strict "$output_app"
echo "Packaged and signed $output_app"
echo "Bundle identifier: $bundle_identifier"
echo "Version $version"
echo "Microphone prompt metadata and audio-input entitlement verified; no permission request was made."
echo "Resources: Assets.car, Hull.icns, Hull.icon"
