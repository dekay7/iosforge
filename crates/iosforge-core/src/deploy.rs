//! Safe CI verification and TestFlight deployment (`iosforge deploy`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;

use crate::config::ProjectConfig;
use crate::error::{ForgeError, Result};
use crate::paths::ForgePaths;
use crate::util::{info, ok, run_cmd};

pub fn find_forbidden_files(repo_root: &Path, tree_or_commit: &str) -> Result<Vec<String>> {
    let re = Regex::new(r"(\.p8$|\.p12$|\.mobileprovision$|\.cer$|(^|/)\.env$|AuthKey_)").unwrap();
    let root_s = repo_root.to_string_lossy().to_string();
    let out = run_cmd(
        "git",
        &[
            "-C",
            &root_s,
            "ls-tree",
            "-r",
            "--name-only",
            tree_or_commit,
        ],
        None,
        None,
        true,
        true,
        None,
    )?;
    Ok(out
        .stdout
        .lines()
        .filter(|p| !p.is_empty() && re.is_match(p))
        .map(|p| p.to_string())
        .collect())
}

pub fn create_snapshot_commit(repo_root: &Path) -> Result<String> {
    let root_s = repo_root.to_string_lossy().to_string();
    let idx_out = run_cmd(
        "git",
        &["-C", &root_s, "rev-parse", "--git-path", "index"],
        None,
        None,
        true,
        true,
        None,
    )?;
    let idx_raw = PathBuf::from(idx_out.stdout.trim());
    let git_index = if idx_raw.is_absolute() {
        idx_raw
    } else {
        repo_root.join(idx_raw)
    };

    let head_sha = run_cmd(
        "git",
        &["-C", &root_s, "rev-parse", "HEAD"],
        None,
        None,
        true,
        true,
        None,
    )?
    .stdout
    .trim()
    .to_string();

    let tmp = tempfile::tempdir()?;
    let tmp_index = tmp.path().join("index");
    if git_index.is_file() {
        std::fs::copy(&git_index, &tmp_index)?;
    }

    let mut idx_env: HashMap<String, String> = std::env::vars().collect();
    idx_env.insert(
        "GIT_INDEX_FILE".to_string(),
        tmp_index.to_string_lossy().to_string(),
    );

    run_cmd(
        "git",
        &["-C", &root_s, "add", "-A"],
        None,
        Some(&idx_env),
        true,
        true,
        None,
    )?;
    let tree_sha = run_cmd(
        "git",
        &["-C", &root_s, "write-tree"],
        None,
        Some(&idx_env),
        true,
        true,
        None,
    )?
    .stdout
    .trim()
    .to_string();
    let commit_sha = run_cmd(
        "git",
        &[
            "-C",
            &root_s,
            "commit-tree",
            &tree_sha,
            "-p",
            &head_sha,
            "-m",
            "iosforge ci snapshot",
        ],
        None,
        None,
        true,
        true,
        None,
    )?
    .stdout
    .trim()
    .to_string();

    Ok(commit_sha)
}

fn find_run_id(
    repo_root: &Path,
    workflow: &str,
    sha: &str,
    env: &HashMap<String, String>,
) -> String {
    match run_cmd(
        "gh",
        &[
            "run",
            "list",
            "--workflow",
            workflow,
            "--commit",
            sha,
            "--json",
            "databaseId",
            "--jq",
            ".[0].databaseId // empty",
        ],
        Some(repo_root),
        Some(env),
        true,
        false,
        None,
    ) {
        Ok(out) if out.success() => out.stdout.trim().to_string(),
        _ => String::new(),
    }
}

fn wait_for_run(
    repo_root: &Path,
    workflow: &str,
    sha: &str,
    env: &HashMap<String, String>,
) -> String {
    for _ in 0..18 {
        let rid = find_run_id(repo_root, workflow, sha, env);
        if !rid.is_empty() {
            return rid;
        }
        std::thread::sleep(Duration::from_secs(10));
    }
    String::new()
}

pub fn run_deploy(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    workflow: Option<&str>,
    push_main: bool,
    dry_run: bool,
) -> Result<i32> {
    if !dry_run && paths.find_tool("gh").is_none() {
        return Err(ForgeError::new(
            "GitHub CLI (`gh`) not found. Install it and run `gh auth login`.",
        ));
    }

    let env = paths.build_env();
    let wf = workflow.unwrap_or(&cfg.deploy.workflow);
    let root = &cfg.root;
    let root_s = root.to_string_lossy().to_string();

    let (sha, push_branch) = if push_main {
        let status = run_cmd(
            "git",
            &["-C", &root_s, "status", "--porcelain"],
            None,
            None,
            true,
            true,
            None,
        )?;
        if !status.stdout.trim().is_empty() {
            return Err(ForgeError::with_code(
                format!(
                    "Refusing --main with a dirty working tree:\n{}",
                    status.stdout.trim()
                ),
                2,
            ));
        }
        let head = run_cmd(
            "git",
            &["-C", &root_s, "rev-parse", "HEAD"],
            None,
            None,
            true,
            true,
            None,
        )?
        .stdout
        .trim()
        .to_string();
        (head, cfg.deploy.main_branch.clone())
    } else {
        let snap = create_snapshot_commit(root)?;
        let short = &snap[..12.min(snap.len())];
        (snap.clone(), format!("ci/verify-{short}"))
    };

    let forbidden = find_forbidden_files(root, &sha)?;
    if !forbidden.is_empty() {
        return Err(ForgeError::with_code(
            format!(
                "Refusing to push: commit contains signing material or secret files:\n  {}",
                forbidden.join("\n  ")
            ),
            2,
        ));
    }

    let short = &sha[..12.min(sha.len())];
    if dry_run {
        ok(&format!(
            "Dry run passed: commit {short} clean of secret files, target branch '{push_branch}', workflow '{wf}'."
        ));
        return Ok(0);
    }

    let mut remote_branch: Option<String> = None;
    let result = (|| -> Result<i32> {
        if push_main {
            info(&format!(
                "Pushing HEAD ({short}) to origin/{push_branch}..."
            ));
            let refspec = format!("HEAD:refs/heads/{push_branch}");
            run_cmd(
                "git",
                &["-C", &root_s, "push", "origin", &refspec],
                None,
                Some(&env),
                false,
                true,
                None,
            )?;
        } else {
            info(&format!(
                "Pushing ephemeral snapshot {short} to origin/{push_branch}..."
            ));
            let refspec = format!("{sha}:refs/heads/{push_branch}");
            run_cmd(
                "git",
                &["-C", &root_s, "push", "origin", &refspec],
                None,
                Some(&env),
                false,
                true,
                None,
            )?;
            remote_branch = Some(push_branch.clone());
        }

        let mut run_id = wait_for_run(root, wf, &sha, &env);
        let wf_file = root.join(".github/workflows").join(wf);
        if run_id.is_empty()
            && wf_file.is_file()
            && std::fs::read_to_string(&wf_file)
                .map(|s| s.contains("workflow_dispatch"))
                .unwrap_or(false)
        {
            info(&format!("Dispatching workflow '{wf}' on {push_branch}..."));
            let _ = run_cmd(
                "gh",
                &["workflow", "run", wf, "--ref", &push_branch],
                Some(root),
                Some(&env),
                false,
                false,
                None,
            );
            run_id = wait_for_run(root, wf, &sha, &env);
        }

        if run_id.is_empty() {
            return Err(ForgeError::new(format!(
                "No GitHub Actions run appeared for workflow '{wf}' on {short}."
            )));
        }

        info(&format!("Watching run {run_id} ({wf})..."));
        let watch = run_cmd(
            "gh",
            &["run", "watch", &run_id, "--exit-status", "--interval", "20"],
            Some(root),
            Some(&env),
            false,
            false,
            None,
        )?;
        if !watch.success() {
            if let Ok(failed) = run_cmd(
                "gh",
                &["run", "view", &run_id, "--log-failed"],
                Some(root),
                Some(&env),
                true,
                false,
                None,
            ) {
                let tail: Vec<&str> = failed.stdout.lines().rev().take(120).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                if !tail.is_empty() {
                    println!("{}", tail.join("\n"));
                }
            }
            return Err(ForgeError::with_code(
                format!("Workflow '{wf}' failed (run {run_id})."),
                watch.code,
            ));
        }

        let num = run_cmd(
            "gh",
            &[
                "run", "view", &run_id, "--json", "number", "--jq", ".number",
            ],
            Some(root),
            Some(&env),
            true,
            false,
            None,
        )
        .map(|o| o.stdout.trim().to_string())
        .unwrap_or_else(|_| "?".to_string());
        ok(&format!(
            "Workflow '{wf}' succeeded (run {run_id}, build #{num})"
        ));
        Ok(0)
    })();

    if let Some(ref br) = remote_branch {
        let _ = run_cmd(
            "git",
            &["-C", &root_s, "push", "origin", "--delete", br],
            None,
            Some(&env),
            true,
            false,
            None,
        );
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(repo: &Path, args: &[&str]) -> String {
        let r = repo.to_string_lossy().to_string();
        let mut full = vec!["-C", &r];
        full.extend_from_slice(args);
        run_cmd("git", &full, None, None, true, true, None)
            .unwrap()
            .stdout
            .trim()
            .to_string()
    }

    #[test]
    fn snapshot_commit_and_secret_leak_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test User"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-m", "initial"]);
        let head_before = git(&repo, &["rev-parse", "HEAD"]);

        std::fs::write(repo.join("App.swift"), "struct App {}\n").unwrap();
        let snap = create_snapshot_commit(&repo).unwrap();
        assert_ne!(snap, head_before);
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);
        assert!(find_forbidden_files(&repo, &snap).unwrap().is_empty());

        std::fs::write(repo.join("AuthKey_ABC123.p8"), "secret\n").unwrap();
        let bad_snap = create_snapshot_commit(&repo).unwrap();
        assert_eq!(
            find_forbidden_files(&repo, &bad_snap).unwrap(),
            vec!["AuthKey_ABC123.p8"]
        );

        let paths = ForgePaths {
            home: tmp.path().join("h"),
            state: tmp.path().join("s"),
            signing_dir: tmp.path().join("k"),
        };
        let cfg = crate::config::detect_project_config(&repo);
        assert!(run_deploy(&cfg, &paths, None, false, true).is_err());

        std::fs::remove_file(repo.join("AuthKey_ABC123.p8")).unwrap();
        // Dirty tree rejected in --main mode
        assert!(run_deploy(&cfg, &paths, None, true, true).is_err());
    }
}
