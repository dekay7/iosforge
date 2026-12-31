# iosforge

Build, simulate, test, and deploy iOS apps from **Linux** and **Windows (WSL 2)** without a Mac.

`iosforge` is a self-hosted web app and command line tool, written in **Rust** as a single program. It coordinates [xtool](https://github.com/xtool-org/xtool), [XcodeGen](https://github.com/yonaskolb/XcodeGen), and [x86Sim](https://github.com/x86sim/x86sim) (which powers the simulated iPhone devices, rendering, input, and simulator test execution).

- **Web interface (`iosforge ui`):** Run it on your own Linux machine or WSL 2 and use it from any browser, with sign-in and HTTPS.
- **Toolchain setup (`iosforge setup`):** Installs pinned Swift, `xtool`, `XcodeGen`, and slim Xcode SDKs without root or FUSE.
- **Project scaffolding and adoption (`iosforge init` / `iosforge adopt`):** Creates a ready-to-build SwiftUI app with a Linux-testable Swift core package, unit tests, and GitHub Actions TestFlight workflows.
- **Local builds and bundle checks (`iosforge check`, `iosforge build`):** Runs fast native Swift package tests and compiles `.app` bundles with post-build `Info.plist` and extension verification.
- **Simulated iPhone on Linux and WSL (`iosforge sim`):** Boots Apple's iOS simulator via [x86Sim](https://github.com/x86sim/x86sim), runs `XCTest` suites and UI tests, captures screenshots, and serves the interactive simulator hub at `http://127.0.0.1:7380`.
- **Apple Watch apps:** Builds a Watch app on its own or inside its iPhone app, tests both on a paired simulated iPhone and Watch, and checks the Watch app before a TestFlight upload.
- **Automatic background test runner (`iosforge watch`):** Watches local git branches on a timer and skips redundant simulator runs when app code has not changed.
- **Safe signing and TestFlight deploys (`iosforge signing`, `iosforge deploy`):** Generates keys and CSRs locally, stores reusable certificates and App Store Connect API keys in GitHub Secrets, blocks accidental secret commits, and ships signed Release archives to TestFlight on GitHub's macOS runner.

---

## Footprint

The app itself is small: one 13 MB program using about 10 MB of memory when idle, with no database or other services. **The Apple tools it drives are large.** A full setup with the simulator used about 45 GB on the development machine, and running the simulator needs 8 GB of RAM or more. Without the simulator (checks, builds, and TestFlight deploys) it needs far less disk.

---

## Requirements and Legal Notes

- **OS:** x86-64 Linux (Ubuntu 24.04+, Debian 13, Fedora 40+, Arch, NixOS, or containers) or Windows 10/11 with **WSL 2** (handled automatically by `install.ps1`).
- **Prebuilt install:** No Rust or compiler required on x86-64 Linux or WSL 2 (the installer downloads and verifies a static release binary). Building from source requires `build-essential` and the Rust stable toolchain (`https://rustup.rs`).
- **Disk and RAM:** 45 GB free during iOS simulator unpack (~30 GB after); 8 GB RAM minimum (16 GB recommended).
- **Apple Developer Program ($99/year):** Required to download Xcode from `developer.apple.com` and to sign and upload TestFlight and App Store builds.
- **Apple Software and Licensing:** `iosforge` contains no Apple code, SDKs, or simulator runtimes and never redistributes Apple software. Apple's Xcode and Apple SDKs Agreement restricts Xcode, Apple SDKs, and simulators to Apple-branded computers running macOS. Running the local Linux or WSL build and simulator toolchain is your responsibility, and you are responsible for complying with Apple's agreements. Signed release builds run on GitHub-hosted macOS runners unless you choose `iosforge deploy --local` and accept that risk.
- **Trademarks and Credits:** Built on [x86Sim](https://github.com/x86sim/x86sim) (GPL-3.0), [xtool](https://github.com/xtool-org/xtool) (MIT), and [XcodeGen](https://github.com/yonaskolb/XcodeGen) (MIT). Apple, iOS, iPhone, iPad, Xcode, TestFlight, Swift, App Store, and macOS are trademarks of Apple Inc. `iosforge` is not affiliated with or endorsed by Apple Inc.

---

## Quick Start

### Linux, WSL 2, or Git Bash

```bash
curl -fsSL https://raw.githubusercontent.com/dekay7/iosforge/main/install.sh | sh
```

This downloads and verifies the static Linux x86-64 release binary to `~/.local/bin/iosforge` (falling back to building from source if needed). To build from source instead:

```bash
git clone https://github.com/dekay7/iosforge.git
cd iosforge
./install.sh
```

### Windows 10 / 11 (PowerShell)

The Windows installer has not yet been tested on a real PC.

```powershell
irm https://raw.githubusercontent.com/dekay7/iosforge/main/install.ps1 | iex
```

`install.ps1` sets up WSL 2 if needed, installs `iosforge` inside it, and puts an `iosforge` command on your Windows `PATH`. Run every command below directly from PowerShell or Windows Terminal.

### Open the Web Interface

```bash
iosforge ui                    # this machine only: http://localhost:7390
iosforge ui --host 0.0.0.0     # other devices: https://<machine address>:7390
iosforge key                   # your sign-in key
```

Network access uses HTTPS with a certificate the server creates itself, so your browser warns once. Compare the fingerprint it shows with the one `iosforge ui` printed.

**Signing in gives full control of your user account on that machine**, because projects can run their own commands. Use it for yourself only, and do not expose it to the public internet. To reach it away from home, use a private network such as [Tailscale](https://tailscale.com). See [Security](docs/SECURITY.md).

### First-Time Toolchain Setup

```bash
# 1. Check what is ready on your machine
iosforge doctor

# 2. Install Swift, xtool, and XcodeGen (no root needed)
iosforge setup

# 3. Download Xcode (.xip) from https://developer.apple.com/download/all/
#    then install the slim SDK into xtool:
iosforge setup --xcode ~/Downloads/Xcode_27.xip

# 4. Install the iOS simulator (x86Sim) and create a simulated iPhone
iosforge sim setup
```

### Projects with an Apple Watch App

The iPhone build tools have no watchOS SDK, so these projects use a second set of tools made from the same Xcode download (about 20 GB while installing, 8 GB after, plus 14 GB for the simulated Watch):

```bash
iosforge setup --watchos --xcode ~/Downloads/Xcode_27.xip
iosforge sim setup            # also creates a simulated Watch, paired with the iPhone
iosforge sim test-watch       # opens and tests both apps
```

See [Apple Watch Apps](docs/WATCHOS.md).

### Create and Run Your First iOS App

```bash
iosforge init MyApp --bundle-id com.example.myapp --team-id YOURTEAMID
cd MyApp

iosforge ui           # Open the web interface
iosforge check        # Run fast native Swift core package tests
iosforge build        # Generate .xcodeproj and compile MyApp.app
iosforge sim test     # Run XCTest suite inside the simulated iPhone
iosforge sim hub      # Open interactive iPhone screen at http://127.0.0.1:7380
```

### Adopt an Existing iOS Project

```bash
cd /path/to/your-ios-repo
iosforge adopt --with-workflows
```

---

## Command Reference

| Command | What it does |
| --- | --- |
| `iosforge ui [--host ...] [--port 7390]` | Starts the web interface (projects, builds, simulator, signing, deploys, live logs) |
| `iosforge key [--reset]` | Shows the web sign-in key, or replaces it and signs everyone out |
| `iosforge doctor [--json]` | Checks OS, disk, overlayfs, Swift, XcodeGen, xtool, Xcode SDK, x86Sim, `gh`, signing crypto, and project config |
| `iosforge setup [--xcode <file.xip>]` | Installs pinned Swift, xtool, XcodeGen, and (optionally) the slim Xcode SDK |
| `iosforge setup --watchos --xcode <file.xip>` | Installs the build tools for projects with an Apple Watch app |
| `iosforge init [dir]` | Scaffolds a new iOS app (`iosforge.toml`, `project.yml`, SwiftUI app, Core package, XCTests, GitHub Actions) |
| `iosforge adopt [dir] [--with-workflows]` | Adds `iosforge.toml` (and optionally CI and TestFlight workflows) to an existing iOS repository |
| `iosforge check` | Runs configured guard commands and `swift test` on pure-Swift packages |
| `iosforge build [--target simulator\|device\|watch-simulator\|watch-device]` | Runs XcodeGen and builds the app, then verifies the `.app` bundle, including a Watch app inside it |
| `iosforge sim setup` | Installs `x86Sim`, fetches the iOS runtime and test platform, and creates a simulated iPhone |
| `iosforge sim hub` | Starts the `x86Sim` web UI at `http://127.0.0.1:7380` (works from Windows browsers via WSL 2) |
| `iosforge sim test [--only-testing ...]` | Builds the rig scheme, boots the simulator, runs XCTest bundles and UI tests, and shuts down cleanly. Fails if a filter matches no test |
| `iosforge sim test-watch [--keep-running]` | Installs the iPhone and Watch apps on a paired iPhone and Watch, checks that both stay open, and runs the project's Watch test |
| `iosforge sim --watch start\|stop\|screenshot\|ui` | The same simulator commands for the Watch. `start` also boots its iPhone |
| `iosforge sim ui <args...>` | Drives the simulator (`snapshot`, `tap`, `set-value`, `privacy grant ...`, `launch`) |
| `iosforge sim screenshot <out.png>` | Captures a screenshot from the running simulator |
| `iosforge watch install\|run\|status` | Runs automated checks and cached simulator tests on every new local branch commit. A failure is retried once; `watch run --retry-failed` tries again |
| `iosforge signing request\|store\|asc\|status` | Generates local RSA key and CSR, converts `.cer` to `.p12`, and uploads all 5 TestFlight GitHub Secrets |
| `iosforge deploy [--workflow ...] [--main] [--dry-run]` | Secret-leak guard, then a macOS CI check of your current files on a temporary branch (`ci-macos.yml`), or with `--main` a TestFlight release (`deploy.yml`) |
| `iosforge deploy --local --accept-risk [--dry-run]` | Builds, signs and uploads a TestFlight release on this machine, without GitHub. [Read about the risk first](docs/SIGNING_AND_DEPLOY.md#releasing-without-github) |
| `iosforge update [--check]` | Installs the newest release after verifying it. The web interface shows a notice with an Update button |
| `iosforge xtool ...` / `iosforge x86sim ...` | Direct pass-through to managed tools with `PATH` pre-configured |

---

## Documentation

- [Getting Started (Linux and Windows)](docs/GETTING_STARTED.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Apple Watch Apps](docs/WATCHOS.md)
- [Signing and TestFlight Deployment](docs/SIGNING_AND_DEPLOY.md)
- [Security](docs/SECURITY.md)
- [Troubleshooting and Known Limitations](docs/TROUBLESHOOTING.md)
