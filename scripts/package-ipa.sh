#!/usr/bin/env bash
# Produces an UNSIGNED .ipa (for sideloading tools such as AltStore / Sideloadly,
# which re-sign it with your own certificate).
# Prerequisite: scripts/build-ios.sh and `xcodegen generate` in ios/.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

ARCHIVE="$ROOT/build/Velvet.xcarchive"
rm -rf "$ARCHIVE" "$ROOT/build/ipa"
mkdir -p "$ROOT/build/ipa/Payload"

xcodebuild archive \
  -project ios/Velvet.xcodeproj \
  -scheme Velvet \
  -configuration Release \
  -destination 'generic/platform=iOS' \
  -archivePath "$ARCHIVE" \
  CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY="" \
  | tee "$ROOT/build/xcodebuild-archive.log" | tail -n 25

cp -R "$ARCHIVE/Products/Applications/Velvet.app" "$ROOT/build/ipa/Payload/"
( cd "$ROOT/build/ipa" && zip -qry Velvet-unsigned.ipa Payload )
echo "IPA: $ROOT/build/ipa/Velvet-unsigned.ipa"
