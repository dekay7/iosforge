//! Background commit watcher and content-hash test cache (`iosforge watch`).

use std::path::{Path, PathBuf};

use fs2::FileExt;
use serde::{Deserialize, Serialize};

use crate::builder::run_check;
use crate::config::{load_project_config, project_key, slugify, ProjectConfig};
use crate::error::Result;
use crate::paths::ForgePaths;
use crate::simulator::sim_test;
use crate::util::{info, ok, run_cmd, sha256_hex, warn, with_log};
use crate::watchos::sim_test_watch;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchWatchStatus {
    pub branch: String,
    pub sha: String,
    pub status: String, // "pass" | "fail" | "skip" (nothing to test) | "pending"
}

/// A failure is tried again once, in case it was a passing problem such as a full disk.
const MAX_ATTEMPTS: usize = 2;

pub fn watch_state_dir(cfg: &ProjectConfig, paths: &ForgePaths) -> PathBuf {
    paths.state.join("watch").join(project_key(cfg))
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

/// Test the checked-out commit. Returns whether there was anything to test.
fn test_checkout(
    work: &Path,
    paths: &ForgePaths,
    cache_dir: &Path,
    skip_sim: bool,
) -> Result<bool> {
    let cfg = load_project_config(Some(work), false)?;
    let checked = run_check(&cfg, paths)?;
    let phone_tests = !cfg.sim.test_bundles.is_empty() || !cfg.sim.package_test_targets.is_empty();
    if skip_sim || !(phone_tests || cfg.has_watch_app()) {
        return Ok(checked);
    }
    // The settings that shape the test run count as much as the app's files.
    let settings = serde_json::to_string(&(&cfg.build, &cfg.sim, &cfg.watchos)).unwrap_or_default();
    let tree_hash = compute_app_tree_hash(work, &cfg.watch.watch_paths)?;
    let marker = cache_dir.join(&sha256_hex(format!("{tree_hash}{settings}").as_bytes())[..40]);
    if marker.exists() {
        info("The same app and test settings already passed, so the simulator is not needed.");
    } else {
        if phone_tests {
            sim_test(&cfg, paths, None, None, false)?;
        }
        if cfg.has_watch_app() {
            sim_test_watch(&cfg, paths, None, false)?;
        }
        std::fs::write(&marker, b"")?;
    }
    Ok(true)
}

pub fn run_watch_once(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    skip_sim: bool,
    retry_failed: bool,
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
        let result_file = |kind: &str| results_dir.join(format!("{sha}.{kind}"));
        let attempts = std::fs::read_to_string(result_file("attempts"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if result_file("pass").exists()
            || result_file("skip").exists()
            || (result_file("fail").exists() && attempts >= MAX_ATTEMPTS && !retry_failed)
        {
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
        let short_sha = sha[..7.min(sha.len())].to_string();
        let log = result_file("log");
        let result = with_log(&log, || {
            info(&format!("Testing {branch} {short_sha}"));
            match test_checkout(&work, paths, &cache_dir, skip_sim) {
                Ok(true) => "pass",
                Ok(false) => {
                    info("Nothing to test in this commit.");
                    "skip"
                }
                Err(e) => {
                    warn(&format!("FAILED: {e}"));
                    "fail"
                }
            }
        })?;

        let _ = std::fs::remove_file(result_file("fail"));
        std::fs::rename(&log, result_file(result))?;
        if result == "fail" {
            std::fs::write(result_file("attempts"), (attempts + 1).to_string())?;
            println!("Full log: {}", result_file("fail").display());
        } else {
            let _ = std::fs::remove_file(result_file("attempts"));
        }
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
        } else if results_dir.join(format!("{sha}.skip")).exists() {
            "skip"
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
            "pass" => "PASS    ",
            "fail" => "FAIL    ",
            "skip" => "NO TESTS",
            _ => "PENDING ",
        };
        println!("  {label}  {:<24} {}", item.branch, item.sha);
    }
}

fn service_unit(cfg: &ProjectConfig, paths: &ForgePaths, exe: &Path) -> String {
    // systemd expands `%` and splits on spaces.
    let quote = |s: &str| {
        let s = s
            .replace('%', "%%")
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        format!("\"{s}\"")
    };
    format!(
        "[Unit]\nDescription=iosforge watch for {}\n[Service]\nType=oneshot\nNice=10\nWorkingDirectory={}\nEnvironment={}\nExecStart={} --home {} watch run\n",
        cfg.name.replace('%', "%%"),
        cfg.root.to_string_lossy().replace('%', "%%"),
        quote(&format!("IOSFORGE_STATE={}", paths.state.display())),
        quote(&exe.to_string_lossy()).replace('$', "$$"),
        quote(&paths.home.to_string_lossy()).replace('$', "$$"),
    )
}

pub fn install_systemd_timer(cfg: &ProjectConfig, paths: &ForgePaths) -> Result<()> {
    let unit_name = format!("iosforge-watch-{}", project_key(cfg));
    let uh = dirs::home_dir().unwrap_or_else(|| Path::new(".").to_path_buf());
    let units_dir = uh.join(".config/systemd/user");
    std::fs::create_dir_all(&units_dir)?;

    // Version 0.3.0 named the timer after the project only. Replace this project's old one.
    let old = format!("iosforge-watch-{}", slugify(&cfg.name));
    let old_service = units_dir.join(format!("{old}.service"));
    let ours = format!("WorkingDirectory={}\n", cfg.root.display());
    if std::fs::read_to_string(&old_service).is_ok_and(|s| s.contains(&ours)) {
        let timer = format!("{old}.timer");
        let args = ["--user", "disable", "--now", &timer];
        run_cmd("systemctl", &args, None, None, true, false, None)?;
        std::fs::remove_file(&old_service)?;
        let _ = std::fs::remove_file(units_dir.join(&timer));
    }

    let service = service_unit(cfg, paths, &std::env::current_exe()?);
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
        let outcomes = run_watch_once(&cfg, &paths, true, false).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].0, "main");
        assert_eq!(outcomes[0].2, "pass");

        let outcomes2 = run_watch_once(&cfg, &paths, true, false).unwrap();
        assert!(outcomes2.is_empty());
    }

    fn repo_with_config(root: &Path, config: &str) {
        std::fs::create_dir_all(root.join("App")).unwrap();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);
        std::fs::write(root.join("App/a"), "a").unwrap();
        commit_config(root, config);
    }

    fn commit_config(root: &Path, config: &str) {
        std::fs::write(root.join(CONFIG_FILENAME), config).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-m", "x"]);
    }

    fn test_paths(tmp: &Path) -> ForgePaths {
        ForgePaths {
            home: tmp.join("h"),
            state: tmp.join("s"),
            signing_dir: tmp.join("k"),
        }
    }

    fn run(repo: &Path, paths: &ForgePaths, retry: bool) -> Vec<String> {
        let cfg = load_project_config(Some(repo), false).unwrap();
        let outcomes = run_watch_once(&cfg, paths, false, retry).unwrap();
        outcomes.into_iter().map(|o| o.2).collect()
    }

    #[cfg(unix)]
    #[test]
    fn failures_keep_their_output_and_are_retried_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, paths) = (tmp.path().join("r"), test_paths(tmp.path()));
        let marker = tmp.path().join("fixed");
        let config = format!(
            "[check]\ncommands = [\"echo REAL ERROR; echo ON STDERR >&2; test -e {}\"]\n",
            marker.display()
        );
        repo_with_config(&repo, &config);

        assert_eq!(run(&repo, &paths, false), ["fail"]);
        let cfg = load_project_config(Some(&repo), false).unwrap();
        let results = watch_state_dir(&cfg, &paths).join("results");
        let sha = run_cmd(
            "git",
            &["-C", &repo.to_string_lossy(), "rev-parse", "HEAD"],
            None,
            None,
            true,
            true,
            None,
        )
        .unwrap();
        let log = results.join(format!("{}.fail", sha.stdout.trim()));
        let text = std::fs::read_to_string(log).unwrap();
        assert!(text.contains("\nREAL ERROR\nON STDERR\n"), "{text}");

        assert_eq!(run(&repo, &paths, false), ["fail"]);
        assert!(run(&repo, &paths, false).is_empty());
        std::fs::write(&marker, "").unwrap();
        assert_eq!(run(&repo, &paths, true), ["pass"]);
        assert_eq!(get_watch_status(&cfg, &paths)[0].status, "pass");
    }

    #[test]
    fn a_commit_with_nothing_to_test_does_not_pass() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, paths) = (tmp.path().join("r"), test_paths(tmp.path()));
        repo_with_config(&repo, "");
        assert_eq!(run(&repo, &paths, false), ["skip"]);
        assert!(run(&repo, &paths, false).is_empty());
        let cfg = load_project_config(Some(&repo), false).unwrap();
        assert_eq!(get_watch_status(&cfg, &paths)[0].status, "skip");
    }

    #[test]
    fn projects_with_the_same_name_do_not_share_state() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = test_paths(tmp.path());
        for (dir, command) in [("a", "echo one"), ("b", "echo two")] {
            let repo = tmp.path().join(dir);
            let config =
                format!("[project]\nname = \"Same\"\n[check]\ncommands = [\"{command}\"]\n");
            repo_with_config(&repo, &config);
            assert_eq!(run(&repo, &paths, false), ["pass"]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn changed_test_settings_run_the_simulator_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, paths) = (tmp.path().join("r"), test_paths(tmp.path()));
        let calls = crate::simulator::tests::fake_tools(&paths);
        let config = |bundles: &str| {
            format!("[simulator]\ntest_bundles = [{bundles}]\n[watch]\nwatch_paths = [\"App\"]\n")
        };
        let tests_run = || {
            let text = std::fs::read_to_string(&calls).unwrap();
            text.matches("--test-bundle").count()
        };
        repo_with_config(&repo, &config("\"ATests\""));
        assert_eq!(run(&repo, &paths, false), ["pass"]);
        assert_eq!(tests_run(), 1);
        commit_config(&repo, &format!("# comment\n{}", config("\"ATests\"")));
        assert_eq!(run(&repo, &paths, false), ["pass"]);
        assert_eq!(tests_run(), 1);
        commit_config(&repo, &config("\"ATests\", \"BTests\""));
        assert_eq!(run(&repo, &paths, false), ["pass"]);
        assert_eq!(tests_run(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn service_keeps_the_toolchain_and_state_folders() {
        let mut cfg = crate::config::detect_project_config(Path::new("/tmp"));
        cfg.root = "/work/My 100% App".into();
        let paths = ForgePaths {
            home: "/tools/my forge".into(),
            state: "/state".into(),
            signing_dir: "/k".into(),
        };
        let unit = service_unit(&cfg, &paths, Path::new("/bin/iosforge"));
        assert!(unit.contains("WorkingDirectory=/work/My 100%% App\n"));
        assert!(unit.contains("Environment=\"IOSFORGE_STATE=/state\"\n"));
        assert!(unit.contains("ExecStart=\"/bin/iosforge\" --home \"/tools/my forge\" watch run\n"));
    }
}
