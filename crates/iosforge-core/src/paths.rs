//! Toolchain path resolution, host detection, and PATH construction.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ForgeError, Result};
use crate::util::run_cmd;

pub const DEFAULT_SWIFT_VERSION: &str = "6.4.4";
pub const DEFAULT_XTOOL_VERSION: &str = "2.0.0-beta.6";
pub const DEFAULT_XTOOL_SHA256: &str =
    "3a722e288c298378ca796495f5a50a27f0dc2f39690935d019073b5125a76f39";
pub const DEFAULT_XCODEGEN_VERSION: &str = "2.49.1";
pub const DEFAULT_X86SIM_VERSION: &str = "0.23.0";
pub const DEFAULT_IOS_RUNTIME: &str = "24B8117";
pub const DEFAULT_DEVICE_MODEL: &str = "iPhone 17";
pub const DEFAULT_WATCHOS_RUNTIME: &str = "24S118";
pub const DEFAULT_WATCH_MODEL: &str = "Apple Watch Series 11 (46mm)";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostInfo {
    pub os_name: String,
    pub arch: String,
    pub distro_id: String,
    pub distro_version: String,
    pub is_wsl: bool,
    pub is_container: bool,
}

pub fn detect_host() -> HostInfo {
    let os_name = env::consts::OS.to_lowercase();
    let arch = env::consts::ARCH.to_lowercase();
    let mut distro_id = String::new();
    let mut distro_version = String::new();
    let mut is_wsl = false;
    let mut is_container = false;

    if os_name == "linux" {
        if let Ok(text) = std::fs::read_to_string("/etc/os-release") {
            for line in text.lines() {
                if let Some(val) = line.strip_prefix("ID=") {
                    distro_id = val.trim().trim_matches('"').to_lowercase();
                } else if let Some(val) = line.strip_prefix("VERSION_ID=") {
                    distro_version = val.trim().trim_matches('"').to_string();
                }
            }
        }
        if let Ok(ver) = std::fs::read_to_string("/proc/version") {
            let low = ver.to_lowercase();
            is_wsl = low.contains("microsoft") || low.contains("wsl");
        }
        if env::var_os("WSL_DISTRO_NAME").is_some() || env::var_os("WSL_INTEROP").is_some() {
            is_wsl = true;
        }
        let c_env = env::var("container").unwrap_or_default();
        is_container = Path::new("/.dockerenv").exists()
            || Path::new("/run/.containerenv").exists()
            || matches!(c_env.as_str(), "lxc" | "docker" | "podman");
    }

    HostInfo {
        os_name,
        arch,
        distro_id,
        distro_version,
        is_wsl,
        is_container,
    }
}

#[derive(Debug, Clone)]
pub struct ForgePaths {
    pub home: PathBuf,
    pub state: PathBuf,
    pub signing_dir: PathBuf,
}

impl ForgePaths {
    pub fn resolve(home_override: Option<&Path>) -> Self {
        let user_home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let home = if let Some(ov) = home_override {
            ov.to_path_buf()
        } else if let Ok(env_home) = env::var("IOSFORGE_HOME") {
            crate::util::expand_tilde(&env_home)
        } else {
            user_home.join(".local").join("share").join("iosforge")
        };

        let state = if let Ok(env_state) = env::var("IOSFORGE_STATE") {
            crate::util::expand_tilde(&env_state)
        } else {
            user_home.join(".local").join("state").join("iosforge")
        };

        let signing_dir = if let Ok(env_sign) = env::var("IOSFORGE_SIGNING_DIR") {
            crate::util::expand_tilde(&env_sign)
        } else {
            user_home.join(".config").join("iosforge-signing")
        };

        // Commands run in the project's folder, where a relative path would point elsewhere.
        let absolute = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
        Self {
            home: absolute(home),
            state: absolute(state),
            signing_dir: absolute(signing_dir),
        }
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.home.join("bin")
    }

    pub fn swift_dir(&self) -> PathBuf {
        self.home.join("swift")
    }

    pub fn xtool_dir(&self) -> PathBuf {
        self.home.join("xtool")
    }

    pub fn xcodegen_dir(&self) -> PathBuf {
        self.home.join("xcodegen")
    }

    pub fn x86sim_dir(&self) -> PathBuf {
        self.home.join("x86sim")
    }

    pub fn applebin_dir(&self) -> PathBuf {
        self.home.join("applebin")
    }

    /// Home folder of the Watch build tools. Apart from the user's own, because they and the
    /// iPhone tools would overwrite each other's SDK.
    pub fn watchos_home(&self) -> PathBuf {
        self.home.join("watchos")
    }

    /// Development libraries unpacked for the Watch tools when the system has none.
    pub fn watchos_sysroot(&self) -> PathBuf {
        self.home.join("watchos-sysroot")
    }

    pub(crate) fn tool_dirs(&self) -> Vec<PathBuf> {
        ["swift/usr/bin", "xcodegen", "bin", "applebin"]
            .iter()
            .map(|rel| self.home.join(rel))
            .filter(|dir| dir.is_dir())
            .collect()
    }

    /// Run a project's own command line, with the managed tools first on `PATH`.
    pub fn run_shell(&self, command: &str, cwd: &Path) -> Result<()> {
        let mut env = self.build_env();
        if cfg!(windows) {
            let args = ["/c", command];
            run_cmd("cmd", &args, Some(cwd), Some(&env), false, true, None)?;
            return Ok(());
        }
        // A login shell reads the user's profile, which may replace PATH, so add the tools after it.
        if let Ok(dirs) = env::join_paths(self.tool_dirs()) {
            env.insert(
                "IOSFORGE_TOOL_PATH".to_string(),
                dirs.to_string_lossy().to_string(),
            );
        }
        let script =
            format!("PATH=\"${{IOSFORGE_TOOL_PATH:+$IOSFORGE_TOOL_PATH:}}$PATH\"\n{command}");
        run_cmd(
            "bash",
            &["-lc", &script],
            Some(cwd),
            Some(&env),
            false,
            true,
            None,
        )
        .map_err(|e| {
            ForgeError::with_code(
                format!("Command failed (exit {}): {command}", e.exit_code()),
                e.exit_code(),
            )
        })?;
        Ok(())
    }

    pub fn build_env(&self) -> HashMap<String, String> {
        let mut map: HashMap<String, String> = env::vars().collect();
        let mut prepend = self.tool_dirs();
        if let Some(uh) = dirs::home_dir() {
            let local_bin = uh.join(".local").join("bin");
            if local_bin.is_dir() {
                prepend.push(local_bin);
            }
        }

        if let Some(existing) = env::var_os("PATH") {
            for p in env::split_paths(&existing) {
                if !prepend.contains(&p) {
                    prepend.push(p);
                }
            }
        }

        if let Ok(joined) = env::join_paths(prepend) {
            map.insert("PATH".to_string(), joined.to_string_lossy().to_string());
        }
        map
    }

    pub fn find_tool(&self, name: &str) -> Option<PathBuf> {
        if name == "xtool" {
            let apprun = self.xtool_dir().join("squashfs-root").join("AppRun");
            if is_executable_file(&apprun) {
                return Some(apprun);
            }
        }
        if name == "x86sim" {
            let wrapper = self.bin_dir().join("x86sim");
            if is_executable_file(&wrapper) {
                return Some(wrapper);
            }
            let apprun = self.x86sim_dir().join("squashfs-root").join("AppRun");
            if is_executable_file(&apprun) {
                return Some(apprun);
            }
        }

        let env_map = self.build_env();
        let path_val = env_map.get("PATH")?;
        for dir in env::split_paths(path_val) {
            let cand = dir.join(name);
            if is_executable_file(&cand) {
                return Some(cand);
            }
            #[cfg(windows)]
            {
                for ext in [".exe", ".cmd", ".bat"] {
                    let cand_ext = dir.join(format!("{name}{ext}"));
                    if cand_ext.is_file() {
                        return Some(cand_ext);
                    }
                }
            }
        }
        None
    }

    /// Returns `(program, prefix_args)` to invoke a managed or system tool.
    pub fn tool_cmd(&self, name: &str) -> (String, Vec<String>) {
        match self.find_tool(name) {
            Some(path) => {
                if name == "x86sim" && path.file_name().and_then(|s| s.to_str()) == Some("AppRun") {
                    (
                        path.to_string_lossy().to_string(),
                        vec!["x86sim".to_string()],
                    )
                } else {
                    (path.to_string_lossy().to_string(), Vec::new())
                }
            }
            None => (name.to_string(), Vec::new()),
        }
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_home_becomes_absolute() {
        let paths = ForgePaths::resolve(Some(Path::new("tools")));
        assert!(paths.home.is_absolute() && paths.home.ends_with("tools"));
    }
}
