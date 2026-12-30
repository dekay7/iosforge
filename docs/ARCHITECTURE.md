# Architecture

`iosforge` layers the cheapest, fastest verification first so you rarely spend GitHub macOS runner minutes:

| Stage | Command | Where it runs | Typical time | What it proves |
| --- | --- | --- | --- | --- |
| 1. Core logic & guards | `iosforge check` | Local Linux / WSL 2 | 2–10 s | Pure Swift packages (`swift test`) + repo guard scripts |
| 2. iOS app compile | `iosforge build` | Local Linux / WSL 2 (`xtool` + `XcodeGen`) | 30 s – 3 min | SwiftUI / UIKit compilation, assets, extensions, `Info.plist` |
| 3. Simulated iPhone tests | `iosforge sim test` | Local Linux / WSL 2 (`x86Sim`) | 2–5 min | App-hosted `XCTest` bundles + automated UI flows |
| 4. Background branch watcher | `iosforge watch` | Local systemd user timer | Automatic | Tests every new local commit; skips simulator via content hash when app files didn't change |
| 5. Signed TestFlight release | `iosforge deploy --main` | GitHub Actions (`macos-26`) | 5–12 min | Official Apple-signed Release `.xcarchive` uploaded to App Store Connect / TestFlight |

## Why `iosforge.toml` + `project.yml`?

- **`project.yml`** (XcodeGen) keeps `.xcodeproj` out of git, eliminating merge conflicts and making CI builds 100% reproducible.
- **`iosforge.toml`** captures everything outside XcodeGen: which pure-Swift packages run natively on Linux, which `Info.plist` keys and `PlugIns/` extensions must exist in the built bundle, how `x86Sim` should package and run tests, which paths invalidate the simulator cache, and which GitHub workflow ships releases.
- **Dynamic `.iosforge-rig.yml`**: `xtool` cannot directly build standalone Swift package test products for iOS, so `iosforge sim test` dynamically generates a temporary overlay spec (`.iosforge-rig.yml`) that bundles app tests and configured package tests into the app's `PlugIns/` directory, builds them once, and runs them inside `x86Sim`.

## Windows via WSL 2

Neither `xtool` nor `x86Sim` ships a native Win32 binary because both target Linux x86-64. `iosforge` bridges this cleanly:

1. `install.ps1` installs `iosforge` inside WSL 2 and drops `%LOCALAPPDATA%\iosforge\iosforge.cmd` onto your Windows `PATH`.
2. Running `iosforge ...` from PowerShell or Windows Terminal forwards directly into WSL 2.
3. `iosforge sim hub` starts `x86sim serve --bg` inside WSL 2, and WSL 2's localhost forwarding lets you open the interactive simulated iPhone directly in Chrome/Edge on Windows at `http://127.0.0.1:7380`.
