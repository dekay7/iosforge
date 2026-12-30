//! Toolchain installation for Linux and WSL 2 (`iosforge setup`).

use std::path::Path;

use crate::error::{ForgeError, Result};
use crate::paths::{detect_host, ForgePaths, DEFAULT_XTOOL_SHA256, DEFAULT_XTOOL_VERSION};
use crate::util::{copy_dir_recursive, info, ok, run_cmd, set_executable, sha256_file, warn};

fn swift_platform_slug(distro_id: &str, distro_version: &str) -> (&'static str, &'static str) {
    let major = distro_version.split('.').next().unwrap_or("");
    match distro_id {
        "debian" => {
            if major == "13" {
                ("debian13", "debian13")
            } else {
                ("debian12", "debian12")
            }
        }
        "ubuntu" => {
            if distro_version.starts_with("22.04") {
                ("ubuntu2204", "ubuntu22.04")
            } else {
                ("ubuntu2404", "ubuntu24.04")
            }
        }
        "fedora" => ("fedora41", "fedora41"),
        _ => ("ubuntu2404", "ubuntu24.04"),
    }
}

pub fn install_swift(paths: &ForgePaths, version: &str) -> Result<()> {
    let swift_bin = paths.swift_dir().join("usr/bin/swift");
    if swift_bin.is_file() {
        ok(&format!(
            "Swift already installed at {}",
            swift_bin.display()
        ));
        return Ok(());
    }

    let host = detect_host();
    if host.os_name != "linux" {
        return Err(ForgeError::new(
            "`iosforge setup` installs the Linux toolchain. On Windows, run it inside WSL 2.",
        ));
    }

    let (slug_dir, slug_file) = swift_platform_slug(&host.distro_id, &host.distro_version);
    let name = format!("swift-{version}-RELEASE");
    let url = format!(
        "https://download.swift.org/swift-{version}-release/{slug_dir}/{name}/{name}-{slug_file}.tar.gz"
    );
    info(&format!("Downloading Swift {version} ({slug_file})..."));

    std::fs::create_dir_all(paths.swift_dir())?;
    let tmp = tempfile::tempdir()?;
    let tgz = tmp.path().join("swift.tgz");
    let sig = tmp.path().join("swift.sig");
    let tgz_s = tgz.to_string_lossy().to_string();
    let sig_s = sig.to_string_lossy().to_string();
    let sig_url = format!("{url}.sig");

    run_cmd(
        "curl",
        &["-fsSL", "-o", &tgz_s, &url],
        None,
        None,
        false,
        true,
        None,
    )?;
    run_cmd(
        "curl",
        &["-fsSL", "-o", &sig_s, &sig_url],
        None,
        None,
        false,
        true,
        None,
    )?;

    if paths.find_tool("gpg").is_some() {
        info("Verifying Swift GPG signature...");
        let keys = run_cmd(
            "curl",
            &[
                "-fsSL",
                "--compressed",
                "https://swift.org/keys/all-keys.asc",
            ],
            None,
            None,
            true,
            true,
            None,
        )?;
        let _ = run_cmd(
            "gpg",
            &["-q", "--import"],
            None,
            None,
            true,
            false,
            Some(&keys.stdout),
        );
        run_cmd(
            "gpg",
            &["--verify", &sig_s, &tgz_s],
            None,
            None,
            false,
            true,
            None,
        )?;
    } else {
        warn("gpg not found; skipping Swift signature verification.");
    }

    let dest_s = paths.swift_dir().to_string_lossy().to_string();
    run_cmd(
        "tar",
        &["xzf", &tgz_s, "-C", &dest_s, "--strip-components=1"],
        None,
        None,
        false,
        true,
        None,
    )?;

    let ncurses_target = paths
        .swift_dir()
        .join("usr/lib/swift/linux/libncurses.so.6");
    if host.distro_id == "debian"
        && host.distro_version.starts_with("13")
        && !ncurses_target.exists()
    {
        info(
            "Installing libncurses.so.6 into Swift runtime directory (Debian 13 compatibility)...",
        );
        let ntmp = tempfile::tempdir()?;
        run_cmd(
            "apt-get",
            &["download", "libncurses6"],
            Some(ntmp.path()),
            None,
            false,
            true,
            None,
        )?;
        let deb = std::fs::read_dir(ntmp.path())?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|s| s.to_str()) == Some("deb"))
            .ok_or_else(|| ForgeError::new("apt-get download libncurses6 produced no .deb file"))?;
        let extract_dir = ntmp.path().join("ncurses");
        let deb_s = deb.to_string_lossy().to_string();
        let ex_s = extract_dir.to_string_lossy().to_string();
        run_cmd(
            "dpkg-deb",
            &["-x", &deb_s, &ex_s],
            None,
            None,
            false,
            true,
            None,
        )?;

        let lib_dir = extract_dir.join("usr/lib/x86_64-linux-gnu");
        let dest_dir = paths.swift_dir().join("usr/lib/swift/linux");
        std::fs::create_dir_all(&dest_dir)?;
        for entry in std::fs::read_dir(&lib_dir)? {
            let entry = entry?;
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname.starts_with("libncurses.so.6") {
                std::fs::copy(entry.path(), dest_dir.join(fname))?;
            }
        }
    }

    ok(&format!("Swift {version} installed"));
    Ok(())
}

pub fn install_xtool(
    paths: &ForgePaths,
    version: &str,
    expected_sha256: Option<&str>,
) -> Result<()> {
    let apprun = paths.xtool_dir().join("squashfs-root/AppRun");
    if apprun.is_file() {
        ok(&format!("xtool already installed at {}", apprun.display()));
        return Ok(());
    }

    let host = detect_host();
    if !matches!(host.arch.as_str(), "x86_64" | "amd64") {
        return Err(ForgeError::new(format!(
            "Unsupported architecture for xtool AppImage: {}",
            host.arch
        )));
    }

    let url = format!(
        "https://github.com/xtool-org/xtool/releases/download/{version}/xtool-x86_64.AppImage"
    );
    info(&format!("Downloading xtool {version}..."));
    std::fs::create_dir_all(paths.xtool_dir())?;

    let tmp = tempfile::tempdir()?;
    let appimage = tmp.path().join("xtool.AppImage");
    let ai_s = appimage.to_string_lossy().to_string();
    run_cmd(
        "curl",
        &["-fsSL", "-o", &ai_s, &url],
        None,
        None,
        false,
        true,
        None,
    )?;

    if let Some(expected) = expected_sha256 {
        let actual = sha256_file(&appimage)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(ForgeError::new(format!(
                "xtool SHA-256 mismatch: expected {expected}, got {actual}"
            )));
        }
    }

    set_executable(&appimage)?;
    run_cmd(
        &ai_s,
        &["--appimage-extract"],
        Some(&paths.xtool_dir()),
        None,
        true,
        true,
        None,
    )?;
    ok(&format!("xtool {version} installed"));
    Ok(())
}

pub fn install_xcodegen(paths: &ForgePaths, version: &str) -> Result<()> {
    let binary = paths.xcodegen_dir().join("xcodegen");
    if binary.is_file() {
        ok(&format!(
            "XcodeGen already installed at {}",
            binary.display()
        ));
        return Ok(());
    }

    info(&format!("Building XcodeGen {version} from source..."));
    let env = paths.build_env();
    std::fs::create_dir_all(paths.xcodegen_dir())?;

    let tmp = tempfile::tempdir()?;
    let repo_dir = tmp.path().join("XcodeGen");
    let repo_s = repo_dir.to_string_lossy().to_string();
    run_cmd(
        "git",
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            "-b",
            version,
            "https://github.com/yonaskolb/XcodeGen",
            &repo_s,
        ],
        None,
        Some(&env),
        false,
        true,
        None,
    )?;
    run_cmd(
        "swift",
        &["build", "-c", "release", "--product", "xcodegen"],
        Some(&repo_dir),
        Some(&env),
        false,
        true,
        None,
    )?;

    std::fs::copy(repo_dir.join(".build/release/xcodegen"), &binary)?;
    set_executable(&binary)?;
    let presets_dest = paths.xcodegen_dir().join("SettingPresets");
    if presets_dest.exists() {
        std::fs::remove_dir_all(&presets_dest)?;
    }
    copy_dir_recursive(&repo_dir.join("SettingPresets"), &presets_dest)?;
    ok(&format!("XcodeGen {version} installed"));
    Ok(())
}

pub fn link_apple_helpers(paths: &ForgePaths) -> Result<()> {
    if let Some(uh) = dirs::home_dir() {
        let lipo_src = uh.join(".config/xtool/components/darwin-toolchain/bin/lipo");
        if lipo_src.is_file() {
            std::fs::create_dir_all(paths.applebin_dir())?;
            let lipo_dst = paths.applebin_dir().join("lipo");
            let _ = std::fs::remove_file(&lipo_dst);
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&lipo_src, &lipo_dst)?;
            }
            #[cfg(not(unix))]
            {
                std::fs::copy(&lipo_src, &lipo_dst)?;
            }
        }
    }
    Ok(())
}

pub fn install_xcode_sdk(paths: &ForgePaths, xip_path: &Path) -> Result<()> {
    if !xip_path.exists() {
        return Err(ForgeError::new(format!(
            "Xcode archive not found: {}",
            xip_path.display()
        )));
    }
    println!(
        "Note: Apple licenses Xcode, its SDKs, and simulators for Apple-branded hardware.\n\
         Installing the SDK locally on Linux/WSL is your choice; signed App Store and TestFlight\n\
         releases run on GitHub-hosted macOS runners."
    );
    let (prog, prefix) = paths.tool_cmd("xtool");
    let xip_s = xip_path.to_string_lossy().to_string();
    let mut args: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
    args.extend(["xcode", "install", "--slim", &xip_s]);
    info(&format!(
        "Installing slim Xcode SDK from {}...",
        xip_path.display()
    ));
    run_cmd(
        &prog,
        &args,
        None,
        Some(&paths.build_env()),
        false,
        true,
        None,
    )?;
    link_apple_helpers(paths)?;
    ok("Xcode SDK installed into xtool");
    Ok(())
}

pub fn run_setup(
    paths: &ForgePaths,
    xcode_xip: Option<&Path>,
    swift_version: &str,
    xtool_version: &str,
    xcodegen_version: &str,
) -> Result<()> {
    std::fs::create_dir_all(paths.bin_dir())?;
    let expected_sha = if xtool_version == DEFAULT_XTOOL_VERSION {
        Some(DEFAULT_XTOOL_SHA256)
    } else {
        None
    };

    install_swift(paths, swift_version)?;
    install_xtool(paths, xtool_version, expected_sha)?;
    install_xcodegen(paths, xcodegen_version)?;
    link_apple_helpers(paths)?;

    if let Some(xip) = xcode_xip {
        install_xcode_sdk(paths, xip)?;
    } else {
        println!();
        info("Next steps:");
        println!("  1. Download Xcode (.xip) from https://developer.apple.com/download/all/");
        println!("  2. Run: iosforge setup --xcode /path/to/Xcode.xip");
        println!("  3. Run: iosforge sim setup");
    }
    Ok(())
}
