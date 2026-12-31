# Troubleshooting & Known Limitations

## Common Environment Fixes

### Proxmox / LXC Containers: `overlay` Missing
`x86Sim` requires `overlayfs`. In a Proxmox LXC container, load the module on the Proxmox host:
```bash
modprobe overlay
```
And ensure the container has at least 45 GB free during simulator unpack (~30 GB after).

### Optional GPU Acceleration in LXC
`x86Sim` draws on the CPU by default. To pass a host render device into an LXC container for faster graphics:
```bash
pct set <ctid> --dev0 /dev/dri/renderD128,mode=0666
```

### Debian 13: `libncurses.so.6` Not Found
`iosforge setup` automatically extracts `libncurses.so.6` into `~/.local/share/iosforge/swift/usr/lib/swift/linux/` (without root). Do **not** set `LD_LIBRARY_PATH` globally, as it breaks `xtool`'s bundled libraries.

### Containers / WSL Without FUSE
`iosforge setup` and `iosforge sim setup` unpack AppImages with `--appimage-extract` and invoke `squashfs-root/AppRun` directly, so FUSE is never required.

### Using a Custom Toolchain Directory
If you already have a compatible Swift, `xtool`, `XcodeGen`, and `x86Sim` toolchain installed in another directory, point `iosforge` to it with `IOSFORGE_HOME=/path/to/toolchain` or `--home /path/to/toolchain`.

### `unable to find sdk 'watchos'`
The project has a Watch app that `iosforge.toml` does not mention. Add its scheme under `[watchos]`, see [Apple Watch Apps](WATCHOS.md).

### `unknown field` in `iosforge.toml`
A setting is misspelled or in the wrong section. The message lists the valid names. Versions up to 0.3.0 ignored such settings.

### A Watched Commit Failed
`iosforge watch run` prints where the full log is saved. Each failure is retried once automatically. To test it again after fixing your machine, run `iosforge watch run --retry-failed`. `NO TESTS` means the commit has nothing configured to test.

### Windows (WSL 2): Slow Builds
Keep repositories inside the Linux filesystem (`~/projects/...`), not under `/mnt/c/...`. Cross-filesystem I/O in WSL 2 is significantly slower for Swift compilation.

---

## Known Limitations of Non-Mac iOS Development

- **App Intents metadata on Linux:** `xtool` on Linux currently skips App Intents metadata extraction. Verify interactive App Intent buttons on a real device via TestFlight or on a GitHub macOS runner.
- **Vision image classification in the simulator:** Apple's iOS simulator Vision image classifier returns placeholder/constant labels. Test camera and Vision recognition on a real device (via TestFlight) or with a macOS host probe.
- **Hardware-only features:** Shake gestures, camera capture, hardware volume buttons, true speaker loudness, and push notifications still require a physical iPhone (easily installed via TestFlight once `iosforge deploy --main` runs).
- **Single iOS runtime in `x86Sim`:** `x86Sim` runs the configured simulator runtime (e.g., iOS 27.2). Use `iosforge deploy --workflow ci-macos.yml` when you need to verify against an older iOS simulator version on GitHub's macOS runner.
