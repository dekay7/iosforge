# Getting Started with iosforge

This guide walks through setting up `iosforge` from scratch on Linux or Windows.

## 1. Prerequisites

- **Apple Developer Program ($99/year):** Needed to download Xcode `.xip` from `developer.apple.com` and to upload TestFlight and App Store builds.
- **GitHub account and `gh` CLI:** Needed for `iosforge signing` and `iosforge deploy` (`gh auth login`).
- **Hardware:** x86-64 CPU, 8–16 GB RAM, 45 GB free disk space during simulator setup (~30 GB after). A Vulkan GPU speeds up the simulator, but CPU rendering works out of the box.

## 2. Install `iosforge`

### Linux (Debian 13, Ubuntu 24.04+, Fedora 40+, Arch, NixOS) or WSL 2

```bash
curl -fsSL https://raw.githubusercontent.com/dekay7/iosforge/main/install.sh | sh
```

Ensure `~/.local/bin` is on your `PATH`.

To build from source instead, install a C compiler and [Rust](https://rustup.rs), then clone and run `./install.sh`:

```bash
sudo apt install build-essential curl git
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
git clone https://github.com/dekay7/iosforge.git
cd iosforge
./install.sh
```

### Windows 10 / 11

1. Make sure WSL 2 is enabled (`wsl --install -d Ubuntu-24.04` in an Administrator PowerShell if you don't have WSL yet, then reboot).
2. Run in PowerShell:

```powershell
irm https://raw.githubusercontent.com/dekay7/iosforge/main/install.ps1 | iex
```

3. Open a new terminal. `iosforge` now runs inside WSL 2 automatically.
   - **Tip:** Keep your iOS project repositories inside the WSL Linux filesystem (e.g., `~/projects/MyApp`), not under `/mnt/c/`, for much faster Swift builds and file watching.
   - Open your editor (VS Code, Cursor, etc.) connected to WSL.

Then open the web interface with `iosforge ui` and sign in with the key shown by `iosforge key`. See [Security](SECURITY.md) before using it from another device.

## 3. Install the iOS Toolchain

```bash
iosforge setup
```

This downloads and verifies (without root):
1. **Swift** (matched to your Linux distro, with GPG signature verification and automatic Debian 13 `libncurses.so.6` handling).
2. **xtool 2.x** (AppImage extracted so it works without FUSE in containers and WSL).
3. **XcodeGen** (built from source with `SettingPresets` preserved).

Next, download Xcode (`.xip`, **not** `.aea`) from [developer.apple.com/download/all/](https://developer.apple.com/download/all/) and install the slim SDK:

```bash
iosforge setup --xcode ~/Downloads/Xcode.xip
```

## 4. Set Up the Simulated iPhone

```bash
iosforge sim setup
```

This installs `x86Sim`, runs `x86sim check` to catch host blockers early, downloads the iOS runtime, wires up the iOS test platform, and creates a simulated iPhone.

To view and interact with the simulated iPhone in your browser (including from Windows via WSL 2 localhost forwarding):

```bash
iosforge sim hub
# Open http://127.0.0.1:7380
```

## 5. Verify Everything

```bash
iosforge doctor
```

Every required row should show `READY`.

## 6. Create or Adopt a Project

New project:

```bash
iosforge init MyApp --bundle-id com.yourname.myapp --team-id YOURTEAMID
cd MyApp
iosforge check
iosforge build
iosforge sim test
```

Existing project:

```bash
cd /path/to/existing-ios-app
iosforge adopt --with-workflows
```

Edit `iosforge.toml` to customize Swift packages, guard commands, simulator test bundles, UI test commands, or deploy settings.
