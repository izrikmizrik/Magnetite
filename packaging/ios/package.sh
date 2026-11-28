#!/usr/bin/env bash
# Wraps Magnetite iOS's executable in Magnetite.app and zips it as an .ipa with an ad hoc
# signature: SideStore and AltStore re-sign it with the player's own Apple ID, TrollStore installs
# it as is. The .ipa holds no Minecraft file (AGENTS.md); the game's prepared files come later.
# Usage: packaging/ios/package.sh <path to the magnetite executable> <output .ipa> [horizon-wasm-std.wasm]
# The third argument is the wasm mods' standard library member (`cargo-horizon-mod wasm-std`): the
# game reads it beside its executable and refuses every wasm mod without it.
set -euo pipefail
binary="$1"
out="$2"
wasm_std="${3:-}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
app="$work/Payload/Magnetite.app"
mkdir -p "$app"
cp "$binary" "$app/magnetite"
chmod 755 "$app/magnetite"
strip -x "$app/magnetite" || true
cp "$root/packaging/ios/Info.plist" "$app/Info.plist"
icon_variant="release"
if [ "${MAGNETITE_ICON_VARIANT:-release}" = "ci" ]; then
  icon_variant="ci"
fi
cp "$root/packaging/ios/icons/$icon_variant"/*.png "$app/"
if [ -n "$wasm_std" ]; then
  cp "$wasm_std" "$app/horizon-wasm-std.wasm"
fi
# Each build its own version, so AltStore and SideStore see a new one as an update.
if [ -n "${MAGNETITE_IOS_VERSION:-}" ]; then
  plutil -replace CFBundleShortVersionString -string "$MAGNETITE_IOS_VERSION" "$app/Info.plist"
fi
if [ -n "${MAGNETITE_IOS_BUILD:-}" ]; then
  plutil -replace CFBundleVersion -string "$MAGNETITE_IOS_BUILD" "$app/Info.plist"
fi
printf 'APPL????' > "$app/PkgInfo"
cp "$root/LICENSE" "$root/THIRD_PARTY_NOTICES.md" "$app/"
plutil -lint "$app/Info.plist"
codesign --force --sign - --timestamp=none "$app" || true
mkdir -p "$(dirname "$out")"
out="$(cd "$(dirname "$out")" && pwd)/$(basename "$out")"
rm -f "$out"
(cd "$work" && zip -qry "$out" Payload)
ls -lh "$out"
file "$app/magnetite"
