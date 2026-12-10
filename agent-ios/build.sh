#!/usr/bin/env bash
# Builds and signs the runner for a physical iPhone, without an xcodebuild
# project (design D20):
#
#   dist/MobipilotRunner-Runner.app       a copy of Xcode's XCTRunner.app
#     MobipilotRunner-Runner              its executable, renamed and thinned to arm64
#     Info.plist                            dev.mobipilot.runner, a launch screen, VERSION
#     embedded.mobileprovision              the development profile signing.py chose
#     PlugIns/MobipilotRunner.xctest/
#       MobipilotRunner                   shim/Runner.m and the agent's static library,
#                                           one MH_BUNDLE linked by clang -bundle
#       Info.plist                          dev.mobipilot.runner.xctest, VERSION
#
#   1. cargo builds the agent (this crate) for aarch64-apple-ios as a static library.
#   2. The iPhoneOS SDK's clang compiles shim/Runner.m and links it with the
#      library into the test bundle's image.
#   3. The template's executable is thinned to arm64: an A12 or later phone runs
#      the fat template's arm64e slice, which refuses the arm64 test bundle. The
#      template gets a UILaunchScreen entry, without which UIKit gives the runner
#      the 320x480-point compatibility size. No XCTest framework is embedded: the
#      template's rpaths and the test manager's DYLD_FRAMEWORK_PATH load them from
#      the developer disk image at /System/Developer.
#   4. The installed development profile goes in, and codesign signs the test
#      bundle, then the app with the team's entitlements.
#
# The team comes from the profile and never enters a tracked file: the
# entitlements are written under out/, and the signed bundle, which embeds the
# profile naming the team and its devices, under dist/; git ignores both.
#
# All optional; with several viable teams build.sh refuses and lists them:
# MOBIPILOT_IOS_TEAM      the development team
# MOBIPILOT_IOS_IDENTITY  the certificate's SHA-1, or part of its name
# MOBIPILOT_IOS_PROFILE   the provisioning profile's name
# MOBIPILOT_IOS_DEVICE    keep only profiles that list this device
#
# Progress goes to stderr; the last line on stdout is the bundle's path.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(dirname "$here")"
name=MobipilotRunner
runner_id=dev.mobipilot.runner
xctest_id=dev.mobipilot.runner.xctest
deployment=17.0
out="$here/out"
app="$here/dist/$name-Runner.app"
xctest="$app/PlugIns/$name.xctest"

die() {
  printf 'build.sh: %s\n' "$*" >&2
  exit 1
}

log() {
  printf '==> %s\n' "$*" >&2
}

version="$(<"$here/VERSION")"
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] ||
  die "VERSION must hold one semantic version such as 0.2.0, found '$version'"

# The team, certificate and profile come from signing.py (see its header): the
# one viable team among the installed development profiles and the keychain's
# valid identities, or a refusal that lists the candidates. --list shows them
# and builds nothing; --device UDID (or MOBIPILOT_IOS_DEVICE) keeps only
# profiles that list the phone.
signing="$here/signing.py"
case "${1:-}" in
--list)
  shift
  exec "$signing" --list "$@"
  ;;
--device)
  [[ -n ${2:-} ]] || die "--device needs a device identifier"
  export MOBIPILOT_IOS_DEVICE="$2"
  ;;
esac

xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1 ||
  die "no iPhoneOS SDK; install Xcode and select it with xcode-select"
developer="$(xcode-select -p)"
platform="$developer/Platforms/iPhoneOS.platform/Developer/Library"
template="$platform/Xcode/Agents/XCTRunner.app"
[[ -d $template ]] || die "no XCTRunner.app template at $template"

# Exit 2 (several teams) and 3 (none viable) have printed their reasons.
choice="$("$signing")" || exit 1
IFS=$'\t' read -r team identity profile profile_name _ <<<"$choice"

mkdir -p "$out" "$(dirname "$app")"

log "cargo: agent-ios $version for aarch64-apple-ios, iOS $deployment"
IPHONEOS_DEPLOYMENT_TARGET="$deployment" cargo build --release --locked \
  --manifest-path "$here/Cargo.toml" -p mobipilot-ios-runner --target aarch64-apple-ios >&2
library="${CARGO_TARGET_DIR:-$root/target}/aarch64-apple-ios/release/libagent_ios.a"
[[ -f $library ]] || die "cargo produced no $library"

log "clang: shim/Runner.m and the agent into one MH_BUNDLE"
cc=(xcrun -sdk iphoneos clang -target "arm64-apple-ios$deployment")
"${cc[@]}" -fobjc-arc -O2 -Wall -F"$platform/Frameworks" -c "$here/shim/Runner.m" -o "$out/Runner.o"
"${cc[@]}" -bundle -o "$out/$name" "$out/Runner.o" "$library" \
  -F"$platform/Frameworks" -framework XCTest -framework UIKit -framework Foundation \
  -framework CoreFoundation -framework CoreGraphics -lobjc -lc++ -lresolv \
  -Wl,-dead_strip \
  -Wl,-rpath,/System/Developer/Library/Frameworks \
  -Wl,-rpath,/System/Developer/Library/PrivateFrameworks \
  -Wl,-rpath,/System/Developer/usr/lib
strip -x "$out/$name"

log "bundle: $(basename "$app") from $(basename "$template"), thinned to arm64"
rm -rf "$app"
cp -R "$template" "$app"
chmod -R u+w "$app"
lipo "$app/XCTRunner" -thin arm64 -output "$app/$name-Runner"
rm "$app/XCTRunner"
rm -f "$app/RunnerEntitlements.plist"
plist="$app/Info.plist"
plutil -replace CFBundleExecutable -string "$name-Runner" "$plist"
plutil -replace CFBundleIdentifier -string "$runner_id" "$plist"
plutil -replace CFBundleName -string "$name-Runner" "$plist"
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
plutil -replace UILaunchScreen -dictionary "$plist"
mkdir -p "$xctest"
cp "$out/$name" "$xctest/$name"
cat >"$xctest/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleExecutable</key><string>$name</string>
  <key>CFBundleIdentifier</key><string>$xctest_id</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundlePackageType</key><string>BNDL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleSupportedPlatforms</key><array><string>iPhoneOS</string></array>
  <key>CFBundleVersion</key><string>1</string>
  <key>DTPlatformName</key><string>iphoneos</string>
  <key>MinimumOSVersion</key><string>$deployment</string>
  <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
  <key>XCTContainsUITests</key><true/>
</dict>
</plist>
PLIST

cp "$profile" "$app/embedded.mobileprovision"
cat >"$out/entitlements.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>application-identifier</key><string>$team.$runner_id</string>
  <key>com.apple.developer.team-identifier</key><string>$team</string>
  <key>get-task-allow</key><true/>
</dict>
</plist>
PLIST

log "codesign: the test bundle, then the app, with certificate ${identity:0:8} and '$profile_name'"
codesign --force --sign "$identity" --timestamp=none "$xctest" 2>&1 | sed 's/^/    /' >&2
codesign --force --sign "$identity" --timestamp=none --entitlements "$out/entitlements.plist" "$app" 2>&1 | sed 's/^/    /' >&2
codesign --verify --deep --strict "$app" >&2

printf '%s\n' "$app"
