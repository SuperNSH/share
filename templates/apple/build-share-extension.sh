#!/usr/bin/env bash
set -euo pipefail

if [ $# -lt 3 ]; then
  echo "usage: $0 <ios|ios-simulator|macos> <app id> <out folder> [app group] [name]" >&2
  exit 2
fi
target=$1 app_id=$2 out=$3
group=${4:-group.$app_id}
name=${5:-Share}
here=$(cd "$(dirname "$0")" && pwd)
arch=$(uname -m)

for value in "$app_id" "$group"; do
  [[ $value =~ ^[A-Za-z0-9.-]+$ ]] || { echo "not an identifier: $value" >&2; exit 2; }
done
[[ $name != *[\<\>\&]* ]] || { echo "the name cannot hold < > or &" >&2; exit 2; }

case $target in
  ios) sdk=iphoneos triple=arm64-apple-ios15.0 platform=iPhoneOS minimum=MinimumOSVersion version=15.0 ;;
  ios-simulator) sdk=iphonesimulator triple=$arch-apple-ios15.0-simulator platform=iPhoneSimulator minimum=MinimumOSVersion version=15.0 ;;
  macos) sdk=macosx triple=$arch-apple-macos12.0 platform=MacOSX minimum=LSMinimumSystemVersion version=12.0 ;;
  *) echo "unknown target: $target" >&2; exit 2 ;;
esac

bundle=$out/ShareExtension.appex
rm -rf "$bundle"
if [ "$target" = macos ]; then
  contents=$bundle/Contents
  binary=$contents/MacOS/ShareExtension
else
  contents=$bundle
  binary=$bundle/ShareExtension
fi
mkdir -p "$(dirname "$binary")"

# why: an app extension starts in Foundation's NSExtensionMain instead of a main of its own.
xcrun --sdk "$sdk" swiftc -target "$triple" -swift-version 5 -O -application-extension -parse-as-library \
  -module-name ShareExtension -emit-executable -Xlinker -e -Xlinker _NSExtensionMain \
  -o "$binary" "$here/ShareStore.swift" "$here/ShareViewController.swift"

cat >"$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$app_id.ShareExtension</string>
  <key>CFBundleName</key><string>ShareExtension</string>
  <key>CFBundleDisplayName</key><string>$name</string>
  <key>CFBundleExecutable</key><string>ShareExtension</string>
  <key>CFBundlePackageType</key><string>XPC!</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>$minimum</key><string>$version</string>
  <key>CFBundleSupportedPlatforms</key><array><string>$platform</string></array>
  <key>AppGroupId</key><string>$group</string>
  <key>NSExtension</key>
  <dict>
    <key>NSExtensionPointIdentifier</key><string>com.apple.share-services</string>
    <key>NSExtensionPrincipalClass</key><string>ShareViewController</string>
    <key>NSExtensionAttributes</key>
    <dict>
      <key>NSExtensionActivationRule</key>
      <dict>
        <key>NSExtensionActivationSupportsText</key><true/>
        <key>NSExtensionActivationSupportsWebURLWithMaxCount</key><integer>1</integer>
        <key>NSExtensionActivationSupportsImageWithMaxCount</key><integer>16</integer>
        <key>NSExtensionActivationSupportsMovieWithMaxCount</key><integer>16</integer>
        <key>NSExtensionActivationSupportsFileWithMaxCount</key><integer>16</integer>
      </dict>
    </dict>
  </dict>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"
echo "$bundle"
