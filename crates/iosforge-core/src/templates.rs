//! Project and GitHub Actions workflow templates for `iosforge init` and `iosforge adopt`.

pub fn render_project_yml(name: &str, bundle_id: &str, team_id: &str) -> String {
    let prefix = bundle_id
        .rsplit_once('.')
        .map(|(p, _)| p)
        .unwrap_or(bundle_id);
    let team_line = if team_id.is_empty() {
        "    # DEVELOPMENT_TEAM: \"YOUR_TEAM_ID\"".to_string()
    } else {
        format!("    DEVELOPMENT_TEAM: \"{team_id}\"")
    };

    format!(
        r#"name: {name}
options:
  bundleIdPrefix: {prefix}
  deploymentTarget:
    iOS: "18.0"
  xcodeVersion: "16.0"

packages:
  {name}Core:
    path: Packages/{name}Core

settings:
  base:
    SWIFT_VERSION: "6.0"
    MARKETING_VERSION: "0.1.0"
    CURRENT_PROJECT_VERSION: "1"
    CODE_SIGN_STYLE: Automatic
{team_line}

targets:
  {name}:
    type: application
    platform: iOS
    sources:
      - path: {name}
    dependencies:
      - package: {name}Core
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: {bundle_id}
        GENERATE_INFOPLIST_FILE: YES
        INFOPLIST_KEY_UIApplicationSceneManifest_Generation: YES
        INFOPLIST_KEY_UILaunchScreen_Generation: YES
        INFOPLIST_KEY_UISupportedInterfaceOrientations_iPhone: UIInterfaceOrientationPortrait
        ASSETCATALOG_COMPILER_APPICON_NAME: AppIcon

  {name}Tests:
    type: bundle.unit-test
    platform: iOS
    sources:
      - path: {name}Tests
    dependencies:
      - target: {name}
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: {bundle_id}.tests
        GENERATE_INFOPLIST_FILE: YES

schemes:
  {name}:
    build:
      targets:
        {name}: all
        {name}Tests: [test]
    run:
      config: Debug
    test:
      config: Debug
      targets:
        - {name}Tests
"#
    )
}

pub fn render_core_package_swift(name: &str) -> String {
    format!(
        r#"// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "{name}Core",
    products: [
        .library(name: "{name}Core", targets: ["{name}Core"]),
    ],
    targets: [
        .target(name: "{name}Core"),
        .testTarget(name: "{name}CoreTests", dependencies: ["{name}Core"]),
    ]
)
"#
    )
}

pub fn render_core_source(name: &str) -> String {
    format!(
        r#"import Foundation

/// Pure Swift domain logic shared with the iOS app.
/// Runs fast natively on Linux (`iosforge check`) without needing the simulator.
public struct Greeting: Sendable, Equatable {{
    public let recipient: String

    public init(recipient: String) {{
        self.recipient = recipient
    }}

    public var message: String {{
        let trimmed = recipient.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "Hello from {name}!" : "Hello, \(trimmed)!"
    }}
}}
"#
    )
}

pub fn render_core_test(name: &str) -> String {
    format!(
        r#"import XCTest
@testable import {name}Core

final class {name}CoreTests: XCTestCase {{
    func testGreetingUsesRecipientName() {{
        XCTAssertEqual(Greeting(recipient: "World").message, "Hello, World!")
    }}

    func testGreetingFallsBackWhenBlank() {{
        XCTAssertEqual(Greeting(recipient: "   ").message, "Hello from {name}!")
    }}
}}
"#
    )
}

pub fn render_app_swift(name: &str) -> String {
    format!(
        r#"import SwiftUI

@main
struct {name}App: App {{
    var body: some Scene {{
        WindowGroup {{
            ContentView()
        }}
    }}
}}
"#
    )
}

pub fn render_content_view(name: &str) -> String {
    format!(
        r#"import SwiftUI
import {name}Core

struct ContentView: View {{
    @State private var name: String = "iOS"

    var body: some View {{
        VStack(spacing: 16) {{
            Image(systemName: "hammer.fill")
                .font(.system(size: 48))
                .foregroundStyle(.tint)
            Text(Greeting(recipient: name).message)
                .font(.title2.bold())
                .accessibilityIdentifier("greetingLabel")
            TextField("Your name", text: $name)
                .textFieldStyle(.roundedBorder)
                .padding(.horizontal, 32)
                .accessibilityIdentifier("nameField")
        }}
        .padding()
    }}
}}
"#
    )
}

pub fn render_app_test(name: &str) -> String {
    format!(
        r#"import XCTest
@testable import {name}
@testable import {name}Core

final class {name}Tests: XCTestCase {{
    func testAppLinksCorePackage() {{
        let greeting = Greeting(recipient: "{name}")
        XCTAssertTrue(greeting.message.contains("{name}"))
    }}
}}
"#
    )
}

pub fn render_export_options_plist(team_id: &str) -> String {
    let team = if team_id.is_empty() {
        "YOUR_APPLE_TEAM_ID"
    } else {
        team_id
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>method</key>
	<string>app-store-connect</string>
	<key>destination</key>
	<string>upload</string>
	<key>teamID</key>
	<string>{team}</string>
	<key>signingStyle</key>
	<string>automatic</string>
	<key>uploadSymbols</key>
	<true/>
	<key>manageAppVersionAndBuildNumber</key>
	<false/>
</dict>
</plist>
"#
    )
}

pub fn render_ci_linux_workflow(swift_packages: &[String]) -> String {
    let steps = swift_packages
        .iter()
        .map(|p| format!("      - run: swift test --package-path {p}"))
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        r#"name: ci-linux

# Manual by default: run `iosforge check` locally to save private-repo CI minutes.
on:
  workflow_dispatch:

permissions:
  contents: read

concurrency:
  group: ci-linux-${{{{ github.ref }}}}
  cancel-in-progress: true

jobs:
  core:
    runs-on: ubuntu-latest
    container: swift:6.2
    steps:
      - uses: actions/checkout@v7
{steps}
"#
    )
}

pub fn render_ci_macos_workflow(name: &str, scheme: &str) -> String {
    format!(
        r#"name: ci-macos

# Manual by default: macOS runners consume 10x minutes in private repos.
on:
  workflow_dispatch:

permissions:
  contents: read

concurrency:
  group: ci-macos-${{{{ github.ref }}}}
  cancel-in-progress: true

jobs:
  ios:
    runs-on: macos-26
    timeout-minutes: 45
    steps:
      - uses: actions/checkout@v7

      - name: Install XcodeGen
        run: |
          if ! command -v xcodegen >/dev/null 2>&1; then
            brew install xcodegen
          fi

      - name: Generate Xcode project
        run: xcodegen generate

      - name: Choose simulator
        run: |
          SIM_NAME="$(xcrun simctl list devices available -j | python3 -c '
          import json, sys
          data = json.load(sys.stdin)
          names = set()
          for runtime, devices in data["devices"].items():
              if "iOS" not in runtime:
                  continue
              for d in devices:
                  if d.get("isAvailable", True) and d["name"].startswith("iPhone"):
                      names.add(d["name"])
          if not names:
              sys.exit("no available iPhone simulator")
          print("iPhone 17" if "iPhone 17" in names else sorted(names)[0])
          ')"
          echo "SIM_NAME=$SIM_NAME" >> "$GITHUB_ENV"

      - name: Build and test
        run: |
          xcodebuild test \
            -project "{name}.xcodeproj" \
            -scheme "{scheme}" \
            -destination "platform=iOS Simulator,name=$SIM_NAME" \
            -derivedDataPath build/DerivedData \
            -resultBundlePath "build/{name}.xcresult" \
            CODE_SIGNING_ALLOWED=NO

      - name: Zero-test guard
        run: |
          xcrun xcresulttool get test-results summary --path "build/{name}.xcresult" > build/summary.json
          python3 -c '
          import json
          total = json.load(open("build/summary.json")).get("totalTestCount") or 0
          print("Tests run:", total)
          raise SystemExit(0 if total > 0 else "test result bundle reports zero tests")
          '
"#
    )
}

pub fn render_deploy_workflow(
    name: &str,
    scheme: &str,
    app_name: &str,
    swift_packages: &[String],
    export_options: &str,
    watch_app_name: &str,
) -> String {
    // App Store Connect refuses a Watch app whose version differs from its iPhone app.
    let watch_check = if watch_app_name.is_empty() {
        String::new()
    } else {
        format!(
            r#"          WATCH="build/{name}.xcarchive/Products/Applications/{app_name}.app/Watch/{watch_app_name}.app/Info.plist"
          test -f "$WATCH" || {{ echo "The Watch app is missing from the archive" >&2; exit 1; }}
          for KEY in CFBundleVersion CFBundleShortVersionString; do
            if [ "$(plutil -extract $KEY raw "$WATCH")" != "$(plutil -extract $KEY raw "$PLIST")" ]; then
              echo "The Watch app's $KEY differs from the iPhone app's" >&2
              exit 1
            fi
          done
"#
        )
    };
    // Without a package that runs on Linux there is nothing to test before the Mac build.
    let (core_job, needs) = if swift_packages.is_empty() {
        (String::new(), "")
    } else {
        let steps: String = swift_packages
            .iter()
            .map(|p| format!("      - run: swift test --package-path {p}\n"))
            .collect();
        (
            format!(
                r#"  core:
    if: github.ref == 'refs/heads/main'
    runs-on: ubuntu-latest
    container: swift:6.2
    timeout-minutes: 15
    steps:
      - uses: actions/checkout@v7
{steps}
"#
            ),
            "    needs: [core]\n",
        )
    };

    format!(
        r#"name: deploy

# Signed Release archive uploaded to TestFlight on GitHub's macOS runner.
# Requires a $99/year Apple Developer Program membership and the 5 GitHub secrets
# configured by `iosforge signing`.
on:
  push:
    branches:
      - main
    paths-ignore:
      - 'docs/**'
      - '*.md'
  workflow_dispatch:

permissions:
  contents: read

concurrency:
  group: deploy-testflight
  cancel-in-progress: false

jobs:
{core_job}  testflight:
{needs}    if: success() && github.ref == 'refs/heads/main'
    runs-on: macos-26
    timeout-minutes: 25
    steps:
      - uses: actions/checkout@v7

      - name: Install XcodeGen
        run: |
          if ! command -v xcodegen >/dev/null 2>&1; then
            brew install xcodegen
          fi

      - name: Generate Xcode project
        run: xcodegen generate

      - name: Write App Store Connect API key
        env:
          ASC_PRIVATE_KEY: ${{{{ secrets.ASC_PRIVATE_KEY }}}}
        run: |
          umask 077
          printf '%s\n' "$ASC_PRIVATE_KEY" > "$RUNNER_TEMP/AuthKey.p8"
          chmod 600 "$RUNNER_TEMP/AuthKey.p8"
          openssl pkey -in "$RUNNER_TEMP/AuthKey.p8" -noout
          echo "KEY_PATH=$RUNNER_TEMP/AuthKey.p8" >> "$GITHUB_ENV"

      - name: Import stored Apple Development certificate
        env:
          DEV_CERT_P12_BASE64: ${{{{ secrets.DEV_CERT_P12_BASE64 }}}}
          DEV_CERT_PASSWORD: ${{{{ secrets.DEV_CERT_PASSWORD }}}}
        run: |
          if [ -z "$DEV_CERT_P12_BASE64" ] || [ -z "$DEV_CERT_PASSWORD" ]; then
            echo "Missing signing secrets. Run: iosforge signing request && iosforge signing store <cert.cer>" >&2
            exit 1
          fi
          umask 077
          KEYCHAIN="$RUNNER_TEMP/signing.keychain-db"
          KEYCHAIN_PASSWORD="$(openssl rand -hex 24)"
          printf '%s' "$DEV_CERT_P12_BASE64" | base64 --decode > "$RUNNER_TEMP/development.p12"
          security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"
          security set-keychain-settings -lut 21600 "$KEYCHAIN"
          security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"
          security import "$RUNNER_TEMP/development.p12" -f pkcs12 -k "$KEYCHAIN" \
            -P "$DEV_CERT_PASSWORD" -T /usr/bin/codesign -T /usr/bin/security
          rm -f "$RUNNER_TEMP/development.p12"
          security set-key-partition-list -S apple-tool:,apple:,codesign: -s \
            -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN" >/dev/null
          security list-keychains -d user -s "$KEYCHAIN" $(security list-keychains -d user | tr -d '"')
          if ! security find-identity -v -p codesigning "$KEYCHAIN" | grep -q 'Apple Development'; then
            echo "The stored certificate is not a valid Apple Development identity." >&2
            exit 1
          fi

      - name: Archive Release build
        env:
          ASC_KEY_ID: ${{{{ secrets.ASC_KEY_ID }}}}
          ASC_ISSUER_ID: ${{{{ secrets.ASC_ISSUER_ID }}}}
          BUILD_NUMBER: ${{{{ github.run_number }}}}
        run: |
          xcodebuild archive \
            -project "{name}.xcodeproj" \
            -scheme "{scheme}" \
            -configuration Release \
            -destination 'generic/platform=iOS' \
            -archivePath "build/{name}.xcarchive" \
            -allowProvisioningUpdates \
            -authenticationKeyPath "$KEY_PATH" \
            -authenticationKeyID "$ASC_KEY_ID" \
            -authenticationKeyIssuerID "$ASC_ISSUER_ID" \
            CURRENT_PROJECT_VERSION="$BUILD_NUMBER"

      - name: Verify build and version numbers
        env:
          BUILD_NUMBER: ${{{{ github.run_number }}}}
        run: |
          PLIST="build/{name}.xcarchive/Products/Applications/{app_name}.app/Info.plist"
          BUILD="$(plutil -extract CFBundleVersion raw "$PLIST")"
          SHORT="$(plutil -extract CFBundleShortVersionString raw "$PLIST")"
          echo "CFBundleVersion: $BUILD"
          echo "CFBundleShortVersionString: $SHORT"
          if [ "$BUILD" != "$BUILD_NUMBER" ]; then
            echo "CFBundleVersion $BUILD does not equal run number $BUILD_NUMBER" >&2
            exit 1
          fi
{watch_check}
      - name: Export and upload to TestFlight
        env:
          ASC_KEY_ID: ${{{{ secrets.ASC_KEY_ID }}}}
          ASC_ISSUER_ID: ${{{{ secrets.ASC_ISSUER_ID }}}}
        run: |
          xcodebuild -exportArchive \
            -archivePath "build/{name}.xcarchive" \
            -exportOptionsPlist {export_options} \
            -exportPath build/export \
            -allowProvisioningUpdates \
            -authenticationKeyPath "$KEY_PATH" \
            -authenticationKeyID "$ASC_KEY_ID" \
            -authenticationKeyIssuerID "$ASC_ISSUER_ID"

      - name: Clean up signing material
        if: always()
        run: |
          rm -f "$RUNNER_TEMP/AuthKey.p8" "$RUNNER_TEMP/development.p12"
          security delete-keychain "$RUNNER_TEMP/signing.keychain-db" 2>/dev/null || true
"#
    )
}

pub fn render_project_gitignore() -> &'static str {
    "*.xcodeproj/\nbuild/\nxtool/\n.build/\n.bsp/\n.iosforge-rig.yml\nxtool.yml\n.DS_Store\n*.p8\n*.p12\n*.cer\n*.mobileprovision\nAuthKey_*\n.env\n"
}

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/AppIcon.png");

pub fn render_app_icon_contents() -> &'static str {
    r#"{
  "images" : [
    {
      "filename" : "AppIcon.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
"#
}
