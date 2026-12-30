//! Background commit watcher and content-hash test cache (`iosforge watch`).

use std::path::{Path, PathBuf};

use fs2::FileExt;
use serde::{Deserialize, Serialize};

use crate::builder::run_check;
use crate::config::{load_project_config, slugify, ProjectConfig};
use crate::error::Result;
use crate::paths::ForgePaths;
use crate::simulator::sim_test;
use crate::util::{info, ok, run_cmd, sha256_hex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchWatchStatus {
    pub branch: String,
    pub sha: String,
    pub status: String, // "pass" | "fail" | "pending"
}

pub fn watch_state_dir(cfg: &ProjectConfig, paths: &ForgePaths) -> PathBuf {
    paths.state.join("watch").join(slugify(&cfg.name))
}

pub fn compute_app_tree_hash(repo_dir: &Path, watch_paths: &[String]) -> Result<String> {
    let repo_s = repo_dir.to_string_lossy().to_string();
    let mut args: Vec<&str> = vec!["-C", &repo_s, "ls-tree", "HEAD"];
    if !watch_paths.is_empty() {
        args.push("--");
        for p in watch_paths {
            args.push(p.as_str());
        }
    }
    let out = run_cmd("git", &args, None, None, true, true, None)?;
    Ok(sha256_hex(out.stdout.as_bytes())[..40].to_string())
}

pub fn run_watch_once(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    skip_sim: bool,
) -> Result<Vec<(String, String, String)>> {
    let state_dir = watch_state_dir(cfg, paths);
    let results_dir = state_dir.join("results");
    let cache_dir = state_dir.join("app-passed");
    std::fs::create_dir_all(&results_dir)?;
    std::fs::create_dir_all(&cache_dir)?;

    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(state_dir.join("lock"))?;
    if lock_file.try_lock_exclusive().is_err() {
        info("Another iosforge watch run is already in progress.");
        return Ok(Vec::new());
    }

    let work = state_dir.join("checkout");
    let repo_s = cfg.root.to_string_lossy().to_string();
    let work_s = work.to_string_lossy().to_string();

    if !work.join(".git").exists() {
        run_cmd(
            "git",
            &["clone", "-q", "--no-checkout", &repo_s, &work_s],
            None,
            None,
            true,
            true,
            None,
        )?;
    }
    run_cmd(
        "git",
        &[
            "-C",
            &work_s,
            "fetch",
            "-q",
            "--prune",
            "origin",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
        None,
        None,
        true,
        true,
        None,
    )?;

    let refs_out = run_cmd(
        "git",
        &[
            "-C",
            &repo_s,
            "for-each-ref",
            "--format=%(refname:short) %(objectname)",
            "refs/heads",
        ],
        None,
        None,
        true,
        true,
        None,
    )?;

    let mut outcomes = Vec::new();
    for line in refs_out.stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((branch, sha)) = trimmed.split_once(' ') else {
            continue;
        };
        let pass_file = results_dir.join(format!("{sha}.pass"));
        let fail_file = results_dir.join(format!("{sha}.fail"));
        if pass_file.exists() || fail_file.exists() {
            continue;
        }

        run_cmd(
            "git",
            &["-C", &work_s, "checkout", "-q", "--force", "--detach", sha],
            None,
            None,
            true,
            true,
            None,
        )?;
        let work_cfg = load_project_config(Some(&work), false)?;
        let mut log_lines = vec![format!(
            "=== iosforge check ({branch} {}) ===",
            &sha[..7.min(sha.len())]
        )];

        let run_res = (|| -> Result<()> {
            run_check(&work_cfg, paths)?;
            if !skip_sim
                && (!work_cfg.sim.test_bundles.is_empty()
                    || !work_cfg.sim.package_test_targets.is_empty())
            {
                let tree_hash = compute_app_tree_hash(&work, &work_cfg.watch.watch_paths)?;
                let marker = cache_dir.join(&tree_hash);
                if marker.exists() {
                    log_lines.push(format!(
                        "sim: app tree {} already passed; skipping simulator",
                        &tree_hash[..12]
                    ));
                } else {
                    log_lines.push(format!(
                        "=== iosforge sim test ({branch} {}) ===",
                        &sha[..7.min(sha.len())]
                    ));
                    sim_test(&work_cfg, paths, None, None, false)?;
                    std::fs::write(&marker, b"")?;
                }
            }
            Ok(())
        })();

        let result = match run_res {
            Ok(()) => "pass",
            Err(e) => {
                log_lines.push(format!("FAILED: {e}"));
                "fail"
            }
        };

        let final_path = results_dir.join(format!("{sha}.{result}"));
        std::fs::write(&final_path, format!("{}\n", log_lines.join("\n")))?;
        let short_sha = sha[..7.min(sha.len())].to_string();
        println!("{branch} {short_sha} {result}");
        outcomes.push((branch.to_string(), short_sha, result.to_string()));
    }

    let _ = lock_file.unlock();
    Ok(outcomes)
}

pub fn get_watch_status(cfg: &ProjectConfig, paths: &ForgePaths) -> Vec<BranchWatchStatus> {
    if !cfg.root.join(".git").exists() {
        return Vec::new();
    }
    let results_dir = watch_state_dir(cfg, paths).join("results");
    let repo_s = cfg.root.to_string_lossy().to_string();
    let Ok(out) = run_cmd(
        "git",
        &[
            "-C",
            &repo_s,
            "for-each-ref",
            "--format=%(refname:short) %(objectname)",
            "refs/heads",
        ],
        None,
        None,
        true,
        false,
        None,
    ) else {
        return Vec::new();
    };

    let mut list = Vec::new();
    for line in out.stdout.lines() {
        let trimmed = line.trim();
        let Some((branch, sha)) = trimmed.split_once(' ') else {
            continue;
        };
        let status = if results_dir.join(format!("{sha}.pass")).exists() {
            "pass"
        } else if results_dir.join(format!("{sha}.fail")).exists() {
            "fail"
        } else {
            "pending"
        };
        list.push(BranchWatchStatus {
            branch: branch.to_string(),
            sha: sha[..7.min(sha.len())].to_string(),
            status: status.to_string(),
        });
    }
    list
}

pub fn print_watch_status(cfg: &ProjectConfig, paths: &ForgePaths) {
    for item in get_watch_status(cfg, paths) {
        let label = match item.status.as_str() {
            "pass" => "PASS   ",
            "fail" => "FAIL   ",
            _ => "PENDING",
        };
        println!("  {label}  {:<24} {}", item.branch, item.sha);
    }
}

pub fn install_systemd_timer(cfg: &ProjectConfig) -> Result<()> {
    let slug = slugify(&cfg.name);
    let unit_name = format!("iosforge-watch-{slug}");
    let uh = dirs::home_dir().unwrap_or_else(|| Path::new(".").to_path_buf());
    let units_dir = uh.join(".config/systemd/user");
    std::fs::create_dir_all(&units_dir)?;

    let exe = std::env::current_exe()?.to_string_lossy().to_string();
    let service = format!(
        "[Unit]\nDescription=iosforge watch for {}\n[Service]\nType=oneshot\nNice=10\nWorkingDirectory={}\nExecStart={exe} watch run\n",
        cfg.name,
        cfg.root.display()
    );
    let timer = format!(
        "[Unit]\nDescription=Poll {} commits every {}\n[Timer]\nOnBootSec={}\nOnUnitInactiveSec={}\n[Install]\nWantedBy=timers.target\n",
        cfg.name, cfg.watch.interval, cfg.watch.interval, cfg.watch.interval
    );

    std::fs::write(units_dir.join(format!("{unit_name}.service")), service)?;
    std::fs::write(units_dir.join(format!("{unit_name}.timer")), timer)?;

    run_cmd(
        "systemctl",
        &["--user", "daemon-reload"],
        None,
        None,
        false,
        true,
        None,
    )?;
    let timer_unit = format!("{unit_name}.timer");
    run_cmd(
        "systemctl",
        &["--user", "enable", "--now", &timer_unit],
        None,
        None,
        false,
        true,
        None,
    )?;
    ok(&format!(
        "Installed and started systemd user timer: {timer_unit} (every {})",
        cfg.watch.interval
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{render_config_toml, CheckConfig, WatchConfig, CONFIG_FILENAME};

    fn git(repo: &Path, args: &[&str]) {
        let r = repo.to_string_lossy().to_string();
        let mut full = vec!["-C", &r];
        full.extend_from_slice(args);
        run_cmd("git", &full, None, None, true, true, None).unwrap();
    }

    #[test]
    fn watch_content_hash_and_branch_run() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join("App")).unwrap();
        std::fs::create_dir_all(repo.join("docs")).unwrap();

        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test User"]);

        std::fs::write(repo.join("App/Main.swift"), "let x = 1\n").unwrap();
        std::fs::write(repo.join("docs/notes.md"), "v1\n").unwrap();

        let mut cfg = crate::config::detect_project_config(&repo);
        cfg.name = "WatchDemo".into();
        cfg.check = CheckConfig {
            swift_packages: vec![],
            commands: vec!["echo ok".into()],
        };
        cfg.watch = WatchConfig {
            watch_paths: vec!["App".into()],
            interval: "2min".into(),
        };
        std::fs::write(repo.join(CONFIG_FILENAME), render_config_toml(&cfg)).unwrap();

        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-m", "initial"]);

        let h1 = compute_app_tree_hash(&repo, &["App".into()]).unwrap();
        std::fs::write(repo.join("docs/notes.md"), "v2\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-m", "docs only"]);
        let h2 = compute_app_tree_hash(&repo, &["App".into()]).unwrap();
        assert_eq!(h1, h2);

        std::fs::write(repo.join("App/Main.swift"), "let x = 2\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-m", "code change"]);
        let h3 = compute_app_tree_hash(&repo, &["App".into()]).unwrap();
        assert_ne!(h2, h3);

        let paths = ForgePaths {
            home: tmp.path().join("h"),
            state: tmp.path().join("s"),
            signing_dir: tmp.path().join("k"),
        };
        let outcomes = run_watch_once(&cfg, &paths, true).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].0, "main");
        assert_eq!(outcomes[0].2, "pass");

        let outcomes2 = run_watch_once(&cfg, &paths, true).unwrap();
        assert!(outcomes2.is_empty());
    }
}
