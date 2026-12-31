//! Environment and project health checks (`iosforge doctor`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{load_project_config, CONFIG_FILENAME};
use crate::paths::{detect_host, ForgePaths};
use crate::util::run_cmd;
use crate::watchos;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub name: String,
    pub status: String, // "ready" | "missing" | "warn"
    pub detail: String,
    pub hint: String,
}

impl CheckResult {
    fn new(name: &str, status: &str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            status: status.to_string(),
            detail: detail.into(),
            hint: hint.into(),
        }
    }
}

fn check_overlayfs() -> bool {
    std::fs::read_to_string("/proc/filesystems")
        .map(|s| s.contains("overlay"))
        .unwrap_or(false)
}

fn disk_free_gb(path: &Path) -> Option<f64> {
    #[cfg(unix)]
    {
        let target = if path.exists() {
            path.to_path_buf()
        } else {
            dirs::home_dir().unwrap_or_else(|| Path::new("/").to_path_buf())
        };
        let target_s = target.to_string_lossy().to_string();
        if let Ok(out) = run_cmd("df", &["-k", &target_s], None, None, true, false, None) {
            if out.success() {
                if let Some(line) = out.stdout.lines().nth(1) {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if cols.len() >= 4 {
                        if let Ok(kb) = cols[3].parse::<f64>() {
                            return Some(kb / (1024.0 * 1024.0));
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    None
}

fn simulator_unpacked() -> bool {
    dirs::home_dir()
        .and_then(|home| std::fs::read_dir(home.join(".local/share/x86sim/runtimes")).ok())
        .is_some_and(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("ios-"))
        })
}

pub fn run_doctor(paths: &ForgePaths, project_dir: Option<&Path>) -> Vec<CheckResult> {
    let mut results = Vec::new();
    let host = detect_host();
    let env = paths.build_env();

    // 1. Host platform
    if host.os_name == "linux" && matches!(host.arch.as_str(), "x86_64" | "amd64") {
        let mut label = format!(
            "Linux x86_64 ({} {})",
            if host.distro_id.is_empty() {
                "unknown"
            } else {
                &host.distro_id
            },
            host.distro_version
        )
        .trim()
        .to_string();
        if host.is_wsl {
            label.push_str(" [WSL 2]");
        } else if host.is_container {
            label.push_str(" [container]");
        }
        results.push(CheckResult::new("Host platform", "ready", label, ""));
    } else if host.os_name == "windows" {
        results.push(CheckResult::new(
            "Host platform",
            "warn",
            "Native Windows detected",
            "Run iosforge through WSL 2 (install.ps1 sets up the `iosforge` Windows command automatically).",
        ));
    } else {
        results.push(CheckResult::new(
            "Host platform",
            "warn",
            format!("{} {}", host.os_name, host.arch),
            "Local iOS builds and x86Sim target x86_64 Linux (or Windows via WSL 2).",
        ));
    }

    // 2. Disk space
    if let Some(free_gb) = disk_free_gb(&paths.home) {
        // The 45 GB are only for unpacking the simulator. Once it is there, builds need little.
        let (warn_below, missing_below, hint) = if simulator_unpacked() {
            (5.0, 0.0, "Builds may run out of space. Free up a few GB.")
        } else {
            (
                45.0,
                15.0,
                "Setting up the simulator needs 45 GB free while unpacking, ~30 GB after.",
            )
        };
        let status = if free_gb < missing_below {
            "missing"
        } else if free_gb < warn_below {
            "warn"
        } else {
            "ready"
        };
        results.push(CheckResult::new(
            "Disk space",
            status,
            format!("{free_gb:.1} GB free"),
            hint,
        ));
    }

    // 3. OverlayFS
    if host.os_name == "linux" {
        if check_overlayfs() {
            results.push(CheckResult::new(
                "OverlayFS",
                "ready",
                "kernel supports overlayfs",
                "",
            ));
        } else {
            let mut hint = "Enable the `overlay` kernel module (`modprobe overlay`).".to_string();
            if host.is_container {
                hint.push_str(" In Proxmox LXC, load `overlay` on the host.");
            }
            results.push(CheckResult::new(
                "OverlayFS",
                "missing",
                "overlay not listed in /proc/filesystems",
                hint,
            ));
        }
    }

    // 4. Swift
    if let Some(swift) = paths.find_tool("swift") {
        let s = swift.to_string_lossy().to_string();
        match run_cmd(&s, &["--version"], None, Some(&env), true, false, None) {
            Ok(out) if out.success() => {
                let first = out.stdout.lines().next().unwrap_or(&s).to_string();
                results.push(CheckResult::new("Swift", "ready", first, ""));
            }
            _ => results.push(CheckResult::new(
                "Swift",
                "missing",
                "failed to run swift",
                "Run `iosforge setup`",
            )),
        }
    } else {
        results.push(CheckResult::new(
            "Swift",
            "missing",
            "not installed",
            "Run `iosforge setup`",
        ));
    }

    // 5. XcodeGen
    if let Some(xg) = paths.find_tool("xcodegen") {
        let s = xg.to_string_lossy().to_string();
        match run_cmd(&s, &["--version"], None, Some(&env), true, false, None) {
            Ok(out) if out.success() => {
                let ver = out.stdout.trim().to_string();
                results.push(CheckResult::new(
                    "XcodeGen",
                    "ready",
                    if ver.is_empty() { s } else { ver },
                    "",
                ));
            }
            _ => results.push(CheckResult::new(
                "XcodeGen",
                "missing",
                "failed to run xcodegen",
                "Run `iosforge setup`",
            )),
        }
    } else {
        results.push(CheckResult::new(
            "XcodeGen",
            "missing",
            "not installed",
            "Run `iosforge setup`",
        ));
    }

    // 6. xtool + 7. Xcode SDK
    if let Some(xt) = paths.find_tool("xtool") {
        let s = xt.to_string_lossy().to_string();
        let ver_out = run_cmd(&s, &["--version"], None, Some(&env), true, false, None);
        match ver_out {
            Ok(out) if out.success() => {
                let ver = out
                    .stdout
                    .lines()
                    .next()
                    .or_else(|| out.stderr.lines().next())
                    .unwrap_or(&s)
                    .to_string();
                results.push(CheckResult::new("xtool", "ready", ver, ""));
            }
            _ => results.push(CheckResult::new(
                "xtool",
                "missing",
                "failed to run xtool",
                "Run `iosforge setup`",
            )),
        }

        let xproc = run_cmd(
            &s,
            &["xcode", "status"],
            None,
            Some(&env),
            true,
            false,
            None,
        );
        let installed = xproc
            .as_ref()
            .map(|o| {
                o.success()
                    && format!("{}{}", o.stdout, o.stderr)
                        .to_lowercase()
                        .contains("status: installed")
            })
            .unwrap_or(false);
        if installed {
            results.push(CheckResult::new(
                "Xcode SDK",
                "ready",
                "installed in xtool",
                "",
            ));
        } else {
            results.push(CheckResult::new(
                "Xcode SDK",
                "missing",
                "not installed in xtool",
                "Download Xcode .xip from developer.apple.com, then run `iosforge setup --xcode <Xcode.xip>`",
            ));
        }
    } else {
        results.push(CheckResult::new(
            "xtool",
            "missing",
            "not installed",
            "Run `iosforge setup`",
        ));
        results.push(CheckResult::new(
            "Xcode SDK",
            "missing",
            "requires xtool",
            "Run `iosforge setup --xcode <Xcode.xip>`",
        ));
    }

    // 8. x86Sim + 9. Simulated devices
    if paths.find_tool("x86sim").is_some() {
        let (prog, prefix) = paths.tool_cmd("x86sim");
        let mut check_args: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
        check_args.push("check");
        match run_cmd(&prog, &check_args, None, Some(&env), true, false, None) {
            Ok(out) if out.success() => {
                results.push(CheckResult::new(
                    "Simulator (x86Sim)",
                    "ready",
                    "x86sim check passed",
                    "",
                ));
            }
            Ok(out) => {
                let tail = format!("{} {}", out.stdout, out.stderr)
                    .lines()
                    .last()
                    .unwrap_or("x86sim check failed")
                    .trim()
                    .to_string();
                results.push(CheckResult::new(
                    "Simulator (x86Sim)",
                    "missing",
                    tail,
                    "Run `iosforge sim setup`",
                ));
            }
            Err(_) => {
                results.push(CheckResult::new(
                    "Simulator (x86Sim)",
                    "missing",
                    "x86sim check failed",
                    "Run `iosforge sim setup`",
                ));
            }
        }

        let mut list_args: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
        list_args.extend(["device", "list"]);
        match run_cmd(&prog, &list_args, None, Some(&env), true, false, None) {
            Ok(out) if out.success() => {
                let devs: Vec<&str> = out
                    .stdout
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect();
                // Inside a configured project, its own phone is the one that matters.
                let wanted = load_project_config(project_dir, true)
                    .ok()
                    .map(|cfg| cfg.sim.device_name)
                    .filter(|name| !devs.iter().any(|d| d.split_whitespace().any(|w| w == name)));
                if let Some(name) = wanted.filter(|_| !devs.is_empty()) {
                    results.push(CheckResult::new(
                        "Simulated devices",
                        "missing",
                        format!("this project's phone '{name}' does not exist"),
                        "Run `iosforge sim setup`",
                    ));
                } else if !devs.is_empty() {
                    results.push(CheckResult::new(
                        "Simulated devices",
                        "ready",
                        format!("{} device(s) configured", devs.len()),
                        "",
                    ));
                } else {
                    results.push(CheckResult::new(
                        "Simulated devices",
                        "missing",
                        "no simulated iPhone created",
                        "Run `iosforge sim setup`",
                    ));
                }
            }
            _ => results.push(CheckResult::new(
                "Simulated devices",
                "missing",
                "unable to list devices",
                "Run `iosforge sim setup`",
            )),
        }
    } else {
        results.push(CheckResult::new(
            "Simulator (x86Sim)",
            "missing",
            "not installed",
            "Run `iosforge sim setup`",
        ));
    }

    // The Watch, for projects that have an app for it
    if let Some(cfg) = load_project_config(project_dir, false)
        .ok()
        .filter(|cfg| cfg.has_watch_app())
    {
        results.push(if watchos::tools_installed(paths) {
            CheckResult::new("Watch build tools", "ready", "watchOS SDK installed", "")
        } else {
            CheckResult::new(
                "Watch build tools",
                "missing",
                "needed because this project has a Watch app",
                "Run `iosforge setup --watchos --xcode <Xcode.xip>`",
            )
        });
        let watch = cfg.watch_device_name();
        results.push(if watchos::watch_device_exists(&cfg, paths) {
            CheckResult::new("Simulated Watch", "ready", watch, "")
        } else {
            CheckResult::new(
                "Simulated Watch",
                "missing",
                format!("'{watch}' does not exist"),
                "Run `iosforge sim setup`",
            )
        });
    }

    // 10. Signing crypto
    if paths.find_tool("openssl").is_some() {
        results.push(CheckResult::new(
            "Signing crypto",
            "ready",
            "openssl available",
            "",
        ));
    } else if paths.find_tool("certtool").is_some() {
        results.push(CheckResult::new(
            "Signing crypto",
            "ready",
            "certtool available",
            "",
        ));
    } else {
        results.push(CheckResult::new(
            "Signing crypto",
            "missing",
            "neither openssl nor certtool found",
            "Install openssl (`sudo apt install openssl` or distro equivalent).",
        ));
    }

    // 11. GitHub CLI
    if let Some(gh) = paths.find_tool("gh") {
        let s = gh.to_string_lossy().to_string();
        match run_cmd(&s, &["auth", "status"], None, Some(&env), true, false, None) {
            Ok(out) if out.success() => results.push(CheckResult::new(
                "GitHub CLI (gh)",
                "ready",
                "authenticated",
                "",
            )),
            _ => results.push(CheckResult::new(
                "GitHub CLI (gh)",
                "warn",
                "installed, not logged in",
                "Run `gh auth login` (needed for `iosforge signing` and `iosforge deploy`).",
            )),
        }
    } else {
        results.push(CheckResult::new(
            "GitHub CLI (gh)",
            "warn",
            "not installed",
            "Install `gh` from https://cli.github.com/ for TestFlight signing and CI deploys.",
        ));
    }

    // 12. Current project
    match load_project_config(project_dir, false) {
        Ok(cfg) => {
            if let Some(ref p) = cfg.config_path {
                results.push(CheckResult::new(
                    "Project config",
                    "ready",
                    format!("{} ({})", cfg.name, p.display()),
                    "",
                ));
            } else if cfg.root.join("project.yml").is_file() {
                results.push(CheckResult::new(
                    "Project config",
                    "warn",
                    format!(
                        "auto-detected {} from project.yml (no {CONFIG_FILENAME})",
                        cfg.name
                    ),
                    "Run `iosforge adopt` to create iosforge.toml.",
                ));
            } else {
                results.push(CheckResult::new(
                    "Project config",
                    "warn",
                    "not inside an iosforge project",
                    "Run `iosforge init MyApp` to scaffold a new iOS app.",
                ));
            }
        }
        Err(e) => results.push(CheckResult::new(
            "Project config",
            "missing",
            e.to_string(),
            "",
        )),
    }

    results
}

pub fn print_doctor_report(results: &[CheckResult], as_json: bool) -> i32 {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(results).unwrap_or_default()
        );
        return if results.iter().all(|r| r.status != "missing") {
            0
        } else {
            1
        };
    }

    println!("iosforge doctor\n");
    let mut missing = 0;
    for r in results {
        let badge = match r.status.as_str() {
            "ready" => "READY  ",
            "warn" => "WARN   ",
            _ => {
                missing += 1;
                "MISSING"
            }
        };
        println!("  {badge}  {:<20} {}", r.name, r.detail);
        if !r.hint.is_empty() && r.status != "ready" {
            println!("           fix: {}", r.hint);
        }
    }
    println!();
    if missing == 0 {
        println!("All required components are ready.");
        0
    } else {
        println!("{missing} required component(s) missing. Follow the hints above.");
        1
    }
}
