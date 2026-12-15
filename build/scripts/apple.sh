#!/bin/sh
# macOS and iOS builds, run natively on a Mac by build.sh (no container can
# run Xcode). Checks the toolchain first, then:
#   macos  the .app in a .dmg for this Mac's CPU, or universal (arm64 +
#          x86_64) when both Rust targets are installed; ad-hoc signed
#          (codesign -s -) and verified; the CLI as a tarball; smoke tests.
#   ios    `tauri ios build`: an Xcode project and an IPA signed for your own
#          device with your Apple ID's development team (APPLE_DEVELOPMENT_TEAM),
#          unsigned without it, or with HELIX_IOS_APPSTORE=1 an App Store build.
# Usage (via build.sh): HELIX_RELEASE=0|1 build/scripts/apple.sh macos|ios
cd "$(dirname "$0")/../.." || exit 1
. build/scripts/common.sh

platform=$1
[ "$(uname -s)" = Darwin ] || die "$platform builds only on macOS"

say "checking the Apple toolchain"
command -v xcodebuild > /dev/null 2>&1 || die "Xcode is missing: install it from the App Store, then run: sudo xcode-select -s /Applications/Xcode.app && sudo xcodebuild -license accept"
xcodebuild -version | head -n 1
xcode-select -p > /dev/null 2>&1 || die "no developer directory: run xcode-select --install"
command -v rustup > /dev/null 2>&1 || die "rustup is missing: https://rustup.rs (the toolchain $RUST_TOOLCHAIN is read from rust-toolchain.toml)"
rustup toolchain list | grep -q "^$RUST_TOOLCHAIN" || rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal
rustc --version | grep -q "$RUST_TOOLCHAIN" || die "rustc is not $RUST_TOOLCHAIN (rust-toolchain.toml)"
command -v node > /dev/null 2>&1 || die "Node.js is missing: install Node $NODE_VERSION (https://nodejs.org or nvm)"
[ "$(node --version)" = "v$NODE_VERSION" ] || say "note: Node $(node --version) is not the pinned v$NODE_VERSION (builds usually still work)"
installed=$(rustup target list --installed)

check_attestation

# An Info.plist registers every link scheme and names our bundle identifier.
check_plist() {
  types=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleURLTypes' "$1") || die "$1 declares no URL types"
  for scheme in $SCHEMES; do
    printf '%s\n' "$types" | grep -qx "[[:space:]]*$scheme" || die "Info.plist does not register $scheme://"
  done
  bundle_id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1")
  [ "$bundle_id" = "$IDENTIFIER" ] || die "the bundle identifier is $bundle_id, not $IDENTIFIER"
}

if [ "$platform" = macos ]; then
  host=$(uname -m)
  case $host in arm64) host_triple=aarch64-apple-darwin; arch=arm64 ;; *) host_triple=x86_64-apple-darwin; arch=x86_64 ;; esac
  if printf '%s\n' "$installed" | grep -q '^aarch64-apple-darwin$' && printf '%s\n' "$installed" | grep -q '^x86_64-apple-darwin$'; then
    targets="aarch64-apple-darwin x86_64-apple-darwin"
    tauri_target=universal-apple-darwin
    arch=universal
  else
    rustup target add "$host_triple" > /dev/null
    targets=$host_triple
    tauri_target=$host_triple
    say "building for $arch only (rustup target add aarch64-apple-darwin x86_64-apple-darwin for a universal build)"
  fi
  out=$(out_dir macos)
  for target in $targets; do cli_build "$target"; done
  mkdir -p app/src-tauri/binaries
  if [ "$arch" = universal ]; then
    lipo -create -output "app/src-tauri/binaries/$NAME-universal-apple-darwin" \
      "$(cli_path aarch64-apple-darwin)" "$(cli_path x86_64-apple-darwin)"
    # Tauri also looks up per-architecture sidecars while compiling each slice.
    sidecar aarch64-apple-darwin
    sidecar x86_64-apple-darwin
    cli=app/src-tauri/binaries/$NAME-universal-apple-darwin
  else
    sidecar "$host_triple"
    cli=$(cli_path "$host_triple")
  fi
  say "smoke: CLI --version"
  "$cli" --version
  tar_binary "$cli" "$out/$(release_name "macos-$arch-cli.tar.gz")"
  frontend
  say "app: tauri build --bundles app,dmg --target $tauri_target ($PROFILE)"
  # CI=true makes Tauri skip the Finder AppleScript that lays out the .dmg
  # window: it times out without a logged-in desktop (e.g. over SSH).
  # shellcheck disable=SC2086
  (cd app && CI=true npx tauri build $TAURI_PROFILE_FLAG --target "$tauri_target" --bundles app,dmg \
      --config src-tauri/tauri.desktop-cli.conf.json --ci)
  bundle=$CARGO_TARGET_DIR/$tauri_target/$PROFILE/bundle
  app_dir=$(ls -d "$bundle"/macos/*.app | head -n 1)
  # This version's disk image only: a kept cache still holds earlier versions' ones.
  dmg=$(ls "$bundle"/dmg/*_"$APP_VERSION"_*.dmg | head -n 1)
  if [ ! -d "$app_dir" ] || [ ! -f "$dmg" ]; then die "tauri produced no .app or .dmg in $bundle"; fi
  say "verify: ad-hoc signature, URL schemes, bundle identifier, bundled CLI"
  codesign --verify --deep --strict --verbose=2 "$app_dir"
  codesign -dv "$app_dir" 2>&1 | grep -E 'Signature=adhoc|Identifier=' || true
  check_plist "$app_dir/Contents/Info.plist"
  [ -x "$app_dir/Contents/MacOS/$NAME" ] || die "the .app does not contain the CLI"
  "$app_dir/Contents/MacOS/$NAME" --version
  say "smoke: app --selftest (opens a window for a few seconds)"
  "$app_dir/Contents/MacOS/$NAME-app" --selftest
  cp "$dmg" "$out/$(release_name "macos-$arch.dmg")"
  checksums "$out"
  exit 0
fi

# ---------------------------------------------------------------------- iOS
[ "$platform" = ios ] || die "unknown platform $platform"
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
  printf '%s\n' "$installed" | grep -q "^$target\$" || rustup target add "$target"
done
# The keyvault plugin's Swift entry points (@_cdecl) are exported by swift-rs
# with llvm-objcopy; without it Xcode 26+ keeps them internal and the link
# fails ("_init_plugin_keyvault" undefined).
rustup component list --toolchain "$RUST_TOOLCHAIN" --installed | grep -q '^llvm-tools' \
  || rustup component add --toolchain "$RUST_TOOLCHAIN" llvm-tools
command -v xcodegen > /dev/null 2>&1 || die "XcodeGen is missing (Tauri generates the Xcode project with it): brew install xcodegen"
command -v pod > /dev/null 2>&1 || die "CocoaPods is missing (tauri ios init runs pod install): brew install cocoapods"
# With APPLE_DEVELOPMENT_TEAM: an IPA signed for your registered devices (needs the
# login keychain unlocked, i.e. run it in Terminal on the Mac, not over SSH).
# Without it: an unsigned IPA for SideStore/AltStore, which sign it with your
# Apple ID when installing (no Apple account in Xcode needed).
# With HELIX_IOS_APPSTORE=1 (and the team): an App Store build for iPhone only,
# signed automatically through an App Store Connect API key (APPLE_API_KEY,
# APPLE_API_ISSUER, APPLE_API_KEY_PATH; the Tauri CLI passes them to Xcode, which
# signs the export in Apple's cloud); HELIX_IOS_UPLOAD=1 also uploads it.
# HELIX_IOS_BUILD_NUMBER: the upload's number within this version (default 1; each
# upload of a version needs a higher one).
if [ "${HELIX_IOS_APPSTORE:-0}" = 1 ]; then
  [ -n "${APPLE_DEVELOPMENT_TEAM:-}" ] || die "an App Store build needs APPLE_DEVELOPMENT_TEAM (the team ID)"
  { [ -n "${APPLE_API_KEY:-}" ] && [ -n "${APPLE_API_ISSUER:-}" ] && [ -r "${APPLE_API_KEY_PATH:-}" ]; } ||
    die "an App Store build needs APPLE_API_KEY, APPLE_API_ISSUER and a readable APPLE_API_KEY_PATH"
  signing=appstore
  ipa_name=ios-appstore.ipa
elif [ -n "${APPLE_DEVELOPMENT_TEAM:-}" ]; then
  signing=signed
  ipa_name=ios.ipa
else
  signing=unsigned
  ipa_name=ios-unsigned.ipa
  say "APPLE_DEVELOPMENT_TEAM is not set: building an unsigned IPA for SideStore/AltStore (they sign it when installing)"
fi
out=$(out_dir ios)
frontend
cd app || exit 1
# A failed earlier init can leave gen/apple without its Xcode project, and one
# generated before the identifier changed builds the wrong bundle: start over.
if ! ls -d src-tauri/gen/apple/*.xcodeproj > /dev/null 2>&1 ||
  ! grep -qsF "$IDENTIFIER" src-tauri/gen/apple/*.xcodeproj/project.pbxproj; then
  rm -rf src-tauri/gen/apple
  say "tauri ios init"
  npx tauri ios init --ci
fi
if [ "$signing" = appstore ]; then
  # iPhone only: the store then asks for no iPad screenshots (owner, 2026-12-15).
  for project in src-tauri/gen/apple/*.xcodeproj/project.pbxproj; do
    sed -i '' 's/TARGETED_DEVICE_FAMILY = "1,2";/TARGETED_DEVICE_FAMILY = 1;/' "$project"
    grep -q 'TARGETED_DEVICE_FAMILY = "1,2"' "$project" && die "$project still targets iPad"
  done
fi
if [ "$signing" = signed ] || [ "$signing" = appstore ]; then
  # The website's alerts arrive through APNs (bots.app_push): a signed build
  # carries the aps-environment entitlement (development for this debugging
  # export; App Store builds get production). The App ID needs Push
  # Notifications turned on. An unsigned IPA has none and gets no pushes.
  entitlements=$(ls src-tauri/gen/apple/*_iOS/*_iOS.entitlements 2> /dev/null | head -n 1)
  if [ -n "$entitlements" ]; then
    /usr/libexec/PlistBuddy -c 'Delete :aps-environment' "$entitlements" > /dev/null 2>&1 || true
    /usr/libexec/PlistBuddy -c 'Add :aps-environment string development' "$entitlements"
  else
    say "no entitlements file in src-tauri/gen/apple: this build gets no push alerts"
  fi
  if [ "$signing" = appstore ]; then
    # Xcode turns the development value into production when it exports for the store.
    # CFBundleVersion: at most three integers, new for each upload of a version:
    # <version as one number, like Android's versionCode>.<HELIX_IOS_BUILD_NUMBER, default 1>
    # (the Tauri CLI's --build-number would append a fourth component).
    bundle_version=$(printf '%s' "$APP_VERSION" | awk -F. '{ printf "%d", $1 * 1000000 + $2 * 1000 + $3 }').${HELIX_IOS_BUILD_NUMBER:-1}
    say "app: tauri ios build --export-method app-store-connect, CFBundleVersion $bundle_version ($PROFILE)"
    # shellcheck disable=SC2086
    npx tauri ios build $TAURI_PROFILE_FLAG --export-method app-store-connect \
      --config "{\"bundle\":{\"iOS\":{\"bundleVersion\":\"$bundle_version\"}}}" --ci
  else
    say "app: tauri ios build --export-method debugging ($PROFILE)"
    # shellcheck disable=SC2086
    npx tauri ios build $TAURI_PROFILE_FLAG --export-method debugging --ci
  fi
else
  say "app: tauri ios build --no-sign ($PROFILE)"
  # shellcheck disable=SC2086
  npx tauri ios build $TAURI_PROFILE_FLAG --no-sign --ci
fi
cd .. || exit 1
ipa=$(find app/src-tauri/gen/apple/build -name '*.ipa' | head -n 1)
if [ -z "$ipa" ] && [ "$signing" = unsigned ]; then
  # An unsigned build stops at the archive: package its .app as Payload/ in a zip (an IPA).
  app_bundle=$(find app/src-tauri/gen/apple/build -type d -name '*.app' -path '*.xcarchive/Products/Applications/*' | head -n 1)
  [ -n "$app_bundle" ] || die "no .app in an .xcarchive under app/src-tauri/gen/apple/build"
  staging=$(mktemp -d)
  mkdir "$staging/Payload"
  ditto "$app_bundle" "$staging/Payload/$(basename "$app_bundle")"
  ipa=$staging/app.ipa
  (cd "$staging" && zip -qry app.ipa Payload)
fi
[ -n "$ipa" ] || die "no IPA produced (open app/src-tauri/gen/apple/*.xcodeproj in Xcode to see the signing error)"
say "verify: IPA contents, URL schemes and bundle identifier"
listing=$(unzip -l "$ipa")
printf '%s\n' "$listing" | grep -q 'Payload/.*\.app/Info.plist' || die "the IPA has no Payload/*.app/Info.plist"
check=$(mktemp -d)
unzip -q "$ipa" 'Payload/*.app/Info.plist' -d "$check"
info=$(find "$check/Payload" -maxdepth 2 -name Info.plist | head -n 1)
check_plist "$info"
/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$info"
/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$info"
/usr/libexec/PlistBuddy -c 'Print :MinimumOSVersion' "$info"
# The background check of the watched accounts (Info.ios.plist).
/usr/libexec/PlistBuddy -c 'Print :BGTaskSchedulerPermittedIdentifiers' "$info" | grep -q 'com.sivilization.anubisauto.signer.accountwatch' \
  || die "Info.plist does not permit the accountwatch background task"
/usr/libexec/PlistBuddy -c 'Print :UIBackgroundModes' "$info" | grep -q 'fetch' || die "Info.plist has no fetch background mode"
cp "$ipa" "$out/$(release_name "$ipa_name")"
if [ "$signing" = appstore ]; then
  /usr/libexec/PlistBuddy -c 'Print :UIDeviceFamily' "$info" | grep -qx '[[:space:]]*1' || die "the App Store build does not target iPhone"
  /usr/libexec/PlistBuddy -c 'Print :UIDeviceFamily' "$info" | grep -qx '[[:space:]]*2' && die "the App Store build still targets iPad"
  if [ "${HELIX_IOS_UPLOAD:-0}" = 1 ]; then
    say "upload: App Store Connect (xcrun altool, API key $APPLE_API_KEY)"
    API_PRIVATE_KEYS_DIR=$(dirname "$APPLE_API_KEY_PATH") xcrun altool --upload-app -f "$ipa" -t ios \
      --apiKey "$APPLE_API_KEY" --apiIssuer "$APPLE_API_ISSUER" || die "the upload to App Store Connect failed"
    say "uploaded: the build appears in App Store Connect (TestFlight) after Apple processes it"
  fi
elif [ "$signing" = signed ]; then
  say "Xcode project: app/src-tauri/gen/apple ; install the IPA with Xcode (Window > Devices and Simulators) or Apple Configurator"
else
  say "install $(release_name "$ipa_name") with SideStore or AltStore on the iPhone (they sign it with your Apple ID)"
fi
checksums "$out"
