//! Finds newer releases and installs one when asked (`iosforge update`). Never updates by itself.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{ForgeError, Result};
use crate::paths::ForgePaths;
use crate::util::{info, ok, run_cmd, set_executable, sha256_file};
use crate::VERSION;

const RELEASES: &str = "https://github.com/dekay7/iosforge/releases";
const ASSET: &str = "iosforge-linux-x86_64.tar.gz";
const CHECK_EVERY: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Cache {
    checked_at: u64,
    latest: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub current: String,
    /// Empty when no check has succeeded yet.
    pub latest: String,
    pub available: bool,
    pub notes_url: String,
    /// Why `iosforge update` cannot replace this copy; empty when it can.
    pub blocked: String,
}

fn releases_url() -> (String, bool) {
    match std::env::var("IOSFORGE_RELEASES_URL") {
        Ok(url) if !url.is_empty() => (url.trim_end_matches('/').to_string(), true),
        _ => (RELEASES.to_string(), false),
    }
}

fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim_start_matches('v').split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let parsed = (next()?, next()?, next()?);
    parts.next().is_none().then_some(parsed)
}

fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse(latest), parse(current)), (Some(a), Some(b)) if a > b)
}

fn curl(args: &[&str]) -> Result<String> {
    let mut full = vec!["-fsSL"];
    if !releases_url().1 {
        full.extend(["--proto", "=https"]);
    }
    full.extend_from_slice(args);
    Ok(run_cmd("curl", &full, None, None, true, true, None)?.stdout)
}

/// GitHub redirects `releases/latest` to the newest release, which avoids its API rate limit.
fn fetch_latest() -> Result<String> {
    let url = format!("{}/latest", releases_url().0);
    let page = curl(&[
        "--max-time",
        "4",
        "-o",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
        "-w",
        "%{url_effective}",
        &url,
    ])?;
    let tag = page.trim().rsplit('/').next().unwrap_or("");
    match parse(tag) {
        Some((a, b, c)) => Ok(format!("{a}.{b}.{c}")),
        None => Err(ForgeError::new(
            "Could not read the latest release version.",
        )),
    }
}

/// Why this copy of the program should not be replaced, if there is a reason.
fn blocked(exe: &Path) -> String {
    if !(cfg!(target_os = "linux") && cfg!(target_arch = "x86_64")) {
        return "Releases are for x86-64 Linux and WSL 2 only.".into();
    }
    if exe.ancestors().any(|d| d.join("CACHEDIR.TAG").is_file()) {
        return "This copy was built from source. Update it with git pull and ./install.sh.".into();
    }
    let dir = exe.parent().unwrap_or(Path::new("/"));
    if tempfile::tempfile_in(dir).is_err() {
        return format!("No permission to change {}.", dir.display());
    }
    String::new()
}

/// The update state, asking GitHub at most twice a day unless `fresh`. Being offline is not an error.
pub fn check(paths: &ForgePaths, exe: &Path, fresh: bool) -> UpdateStatus {
    let file = paths.state.join("update-check.json");
    let mut cache: Cache = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let disabled = std::env::var_os("IOSFORGE_NO_UPDATE_CHECK").is_some_and(|v| !v.is_empty());
    let due = now.abs_diff(cache.checked_at) >= CHECK_EVERY.as_secs();
    if fresh || (due && !disabled) {
        if let Ok(latest) = fetch_latest() {
            cache.latest = latest;
        }
        cache.checked_at = now;
        let _ = std::fs::create_dir_all(&paths.state);
        let _ = std::fs::write(&file, serde_json::to_string(&cache).unwrap_or_default());
    }
    let available = is_newer(&cache.latest, VERSION);
    UpdateStatus {
        current: VERSION.to_string(),
        notes_url: format!("{RELEASES}/tag/v{}", cache.latest),
        blocked: if available {
            blocked(exe)
        } else {
            String::new()
        },
        available,
        latest: cache.latest,
    }
}

/// One line after a command in a terminal when a newer version exists.
pub fn remind(paths: &ForgePaths) {
    if !std::io::stderr().is_terminal() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let status = check(paths, &exe, false);
    if status.available {
        eprintln!(
            "\niosforge {} is available (you have {}). Update with: iosforge update",
            status.latest, status.current
        );
    }
}

/// Verify a downloaded release and put it in place of `exe` in one step.
fn install(downloads: &Path, version: &str, exe: &Path) -> Result<()> {
    let archive = downloads.join(ASSET);
    let sums = std::fs::read_to_string(downloads.join("SHA256SUMS"))?;
    let expected = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == ASSET)
        .map(|(sum, _)| sum)
        .ok_or_else(|| ForgeError::new("The release has no checksum for this download."))?;
    if !sha256_file(&archive)?.eq_ignore_ascii_case(expected) {
        return Err(ForgeError::new(
            "The download does not match its checksum, so it was not installed.",
        ));
    }

    let (archive_s, dir_s) = (archive.to_string_lossy(), downloads.to_string_lossy());
    let args = ["xzf", &*archive_s, "-C", &*dir_s, "iosforge"];
    run_cmd("tar", &args, None, None, true, true, None)?;

    // Renaming within one folder is a single step, so there is always a working program.
    let dir = exe.parent().unwrap_or(Path::new("."));
    let new = tempfile::Builder::new()
        .prefix(".iosforge-update-")
        .tempfile_in(dir)?
        .into_temp_path();
    std::fs::copy(downloads.join("iosforge"), &new)?;
    set_mode_755(&new)?;
    let new_s = new.to_string_lossy();
    let out = run_cmd(&new_s, &["--version"], None, None, true, true, None)?;
    if out.stdout.trim() != format!("iosforge {version}") {
        return Err(ForgeError::new(format!(
            "The download reports '{}' instead of version {version}, so it was not installed.",
            out.stdout.trim()
        )));
    }
    new.persist(exe)
        .map_err(|e| ForgeError::new(format!("Could not replace {}: {e}", exe.display())))?;
    Ok(())
}

fn set_mode_755(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    set_executable(path)
}

pub fn run_update(paths: &ForgePaths, check_only: bool) -> Result<()> {
    let exe: PathBuf = std::env::current_exe()?;
    let latest = fetch_latest()?;
    let status = check(paths, &exe, true);
    if !is_newer(&latest, VERSION) {
        ok(&format!("iosforge {VERSION} is the latest version"));
        return Ok(());
    }
    info(&format!(
        "iosforge {latest} is available (you have {VERSION}). What changed: {}",
        status.notes_url
    ));
    if check_only {
        return Ok(());
    }
    if !status.blocked.is_empty() {
        return Err(ForgeError::new(status.blocked));
    }

    let tmp = tempfile::tempdir()?;
    let base = format!("{}/download/v{latest}", releases_url().0);
    info(&format!("Downloading iosforge {latest}..."));
    for name in [ASSET, "SHA256SUMS"] {
        let out = tmp.path().join(name);
        curl(&["-o", &out.to_string_lossy(), &format!("{base}/{name}")])?;
    }
    install(tmp.path(), &latest, &exe)?;
    ok(&format!("Updated {} to {latest}", exe.display()));
    Ok(())
}

/// Replace the running web server with the program now at `exe`, using the same arguments.
/// Only returns when that fails.
#[cfg(unix)]
pub fn restart(exe: &Path) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env("IOSFORGE_RESTARTED", "1")
        .exec()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A release folder whose program is a script that reports `reports` as its version.
    fn release(dir: &Path, reports: &str, sum: Option<&str>) {
        let program = dir.join("iosforge");
        std::fs::write(&program, format!("#!/bin/sh\necho iosforge {reports}\n")).unwrap();
        set_executable(&program).unwrap();
        let dir_s = dir.to_string_lossy();
        let archive = dir.join(ASSET).to_string_lossy().to_string();
        let args = ["czf", &archive, "-C", &dir_s, "iosforge"];
        run_cmd("tar", &args, None, None, true, true, None).unwrap();
        let real = sha256_file(&dir.join(ASSET)).unwrap();
        let line = format!("{}  {ASSET}\n", sum.unwrap_or(&real));
        std::fs::write(dir.join("SHA256SUMS"), line).unwrap();
    }

    #[test]
    fn only_newer_plain_versions_count() {
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("v1.0.0", "0.9.9"));
        for latest in ["0.3.1", "0.3.0", "", "1.0", "1.0.0-beta", "../1.0.0"] {
            assert!(!is_newer(latest, "0.3.1"), "{latest}");
        }
    }

    #[test]
    fn installs_a_verified_release_and_keeps_the_old_one_otherwise() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        let exe = bin.join("iosforge");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(&exe, "old").unwrap();

        for (reports, sum, problem) in [
            ("9.0.0", Some("0000"), "checksum"),
            ("8.0.0", None, "instead of version"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            release(dir.path(), reports, sum);
            let err = install(dir.path(), "9.0.0", &exe).unwrap_err();
            assert!(err.to_string().contains(problem), "{err}");
            assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        }

        let dir = tempfile::tempdir().unwrap();
        release(dir.path(), "9.0.0", None);
        install(dir.path(), "9.0.0", &exe).unwrap();
        let exe_s = exe.to_string_lossy();
        let out = run_cmd(&exe_s, &["--version"], None, None, true, true, None).unwrap();
        assert_eq!(out.stdout, "iosforge 9.0.0\n");
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1);
    }

    #[test]
    fn a_source_build_is_not_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("release/iosforge");
        std::fs::create_dir(tmp.path().join("release")).unwrap();
        assert_eq!(blocked(&exe), "");
        std::fs::write(tmp.path().join("CACHEDIR.TAG"), "").unwrap();
        assert!(blocked(&exe).contains("built from source"));
    }
}
