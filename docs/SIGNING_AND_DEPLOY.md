# Signing & TestFlight Deployment

Signed Release archives and TestFlight uploads run on GitHub's hosted macOS runner (`macos-26`), or [on your own machine](#releasing-without-github), using your **$99/year Apple Developer Program** membership.

`iosforge` automates the tricky parts so you never hit Apple's certificate limit or accidentally commit a private key.

## Why a Stored Certificate Matters

If you let `xcodebuild -allowProvisioningUpdates` create a fresh certificate on every ephemeral CI runner, Apple's account certificate limit fills up after a handful of deploys and builds start failing.

`iosforge signing` creates **one** RSA 2048 private key on your machine (outside the git repo, `0600` permissions), pairs it with a single Apple Development certificate, packages it as a macOS-compatible `.p12`, and stores it as encrypted GitHub Secrets. Every CI deploy reuses that exact certificate.

## One-Time Setup

### 1. Create the Reusable Apple Development Certificate

```bash
iosforge signing request
```

This writes:
- `~/.config/iosforge-signing/<app>/development.key` (stays local, never committed)
- `~/.config/iosforge-signing/<app>/development.certSigningRequest`

Then:
1. Open [developer.apple.com/account/resources/certificates/add](https://developer.apple.com/account/resources/certificates/add).
2. Select **Apple Development** and upload the `.certSigningRequest`.
3. Download the issued `.cer` file.
4. Pair and upload it to GitHub Secrets:

```bash
iosforge signing store ~/Downloads/development.cer
```

`iosforge` verifies the certificate's public key matches your local private key, wraps it in a `.p12` with a random password, and sets `DEV_CERT_P12_BASE64` and `DEV_CERT_PASSWORD` via `gh secret set`.

### 2. Create an App Store Connect API Key

1. Open [App Store Connect → Users and Access → Integrations → App Store Connect API](https://appstoreconnect.apple.com/access/integrations/api).
2. Generate a Team Key with **App Manager** (or **Admin**) access.
3. Download the `AuthKey_XXXXXXXXXX.p8` file (Apple only lets you download it once).
4. Upload it to GitHub Secrets:

```bash
iosforge signing asc \
  --key-id XXXXXXXXXX \
  --issuer-id 00000000-0000-0000-0000-000000000000 \
  --p8 ~/Downloads/AuthKey_XXXXXXXXXX.p8
```

### 3. Verify Signing Readiness

```bash
iosforge signing status
```

All 5 secrets (`DEV_CERT_P12_BASE64`, `DEV_CERT_PASSWORD`, `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_PRIVATE_KEY`) should report `READY`.

## Deploying to TestFlight

```bash
# Optional: dry-run checks clean tree + secret-leak guard without pushing
iosforge deploy --main --dry-run

# Push clean HEAD to main and watch the TestFlight upload
iosforge deploy --main
```

## Releasing Without GitHub

> **Risk:** Apple's agreement allows its SDKs only on Apple-branded computers. An app signed or uploaded from Linux is built outside those terms, which could put your Apple Developer Program membership at risk. This is not legal advice. The command refuses until you add `--accept-risk`.

```bash
iosforge setup --watchos --xcode ~/Downloads/Xcode.xip    # the release tools; also for apps without a Watch app
iosforge signing asc --local --key-id XXXXXXXXXX --issuer-id 00000000-0000-0000-0000-000000000000 --p8 ~/Downloads/AuthKey_XXXXXXXXXX.p8

iosforge deploy --local --accept-risk --dry-run           # build, sign with a test identity, check, send nothing
iosforge deploy --local --accept-risk                     # the same with your identity, then upload to TestFlight
```

It runs `iosforge check`, builds a Release archive from the committed files, signs the app with its extensions and Watch app, checks the result against what App Store Connect rejects, and uploads it. Nothing is pushed to git.

- **Certificate:** the first release makes an Apple Distribution certificate. Its private key stays in `~/.local/share/iosforge/watchos/.config/omarchy-apple-dev`. Back that folder up: Apple allows only a few of these certificates per team.
- **Build number:** one more than the last number used here or by the GitHub workflow. Set another with `--build-number`. Apple refuses a number twice, so after a local release a GitHub release needs a higher one or a new version.

### Safety Guards Built In

- **Secret-leak guard:** `iosforge deploy` inspects every file in the commit being pushed, and in earlier commits origin does not have yet. It refuses if it finds signing files (`.p8`, `.p12`, `.pfx`, `.cer`, `.mobileprovision`, `AuthKey_*`), `.env` files (except examples such as `.env.example`), or `.key` and `.pem` files that hold a private key.
- **Clean-tree guard:** `--main` refuses to push if there are uncommitted changes, and warns when you are on another branch.
- **Docs-only skip:** `deploy.yml` ignores `docs/**` and `*.md` changes on push so documentation edits don't burn macOS runner minutes.
- **Monotonic build numbers:** `CFBundleVersion` is set to `github.run_number` and verified inside the built `.xcarchive` before upload.
- **Private repo cost protection:** `ci-linux.yml` and `ci-macos.yml` are `workflow_dispatch` only by default, because private GitHub repositories bill macOS runner minutes at 10×.
