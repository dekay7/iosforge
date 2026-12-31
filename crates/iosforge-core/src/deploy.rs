//! Safe CI verification and TestFlight deployment (`iosforge deploy`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde_norway::Value;

use crate::config::ProjectConfig;
use crate::error::{ForgeError, Result};
use crate::paths::ForgePaths;
use crate::util::{info, ok, run_cmd, warn};

pub(crate) fn git_out(repo_root: &Path, args: &[&str]) -> Result<String> {
    let root_s = repo_root.to_string_lossy().to_string();
    let mut full = vec!["-C", &root_s];
    full.extend_from_slice(args);
    Ok(run_cmd("git", &full, None, None, true, true, None)?.stdout)
}

/// Signing material and secret files that pushing `commit` would publish: in the commit itself,
/// or in earlier commits that origin does not have yet (deleting a file does not unpublish it).
pub fn find_forbidden_files(repo_root: &Path, commit: &str) -> Result<Vec<String>> {
    let always = Regex::new(
        r"(?i)(\.(p8|p12|pfx|mobileprovision|provisionprofile|cer|keychain|keychain-db)$|(^|/)\.env(\.[^/]+)?$|AuthKey_)",
    )
    .unwrap();
    let example = Regex::new(r"(?i)\.env\.(example|sample|template|dist|defaults)$").unwrap();
    // Also used by Keynote files and public certificates, so look inside these.
    let maybe = Regex::new(r"(?i)\.(key|pem)$").unwrap();
    let forbidden = |oid: &str, path: &str| {
        if always.is_match(path) {
            return !example.is_match(path);
        }
        maybe.is_match(path)
            && git_out(repo_root, &["cat-file", "blob", oid])
                .map_or(true, |text| text.contains("PRIVATE KEY"))
    };

    // `-z` keeps unusual file names as they are; `--full-tree` covers the whole repository even
    // when the app is in a subfolder.
    let mut found = Vec::new();
    let tree = git_out(repo_root, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    for entry in tree.split('\0') {
        if let Some((meta, path)) = entry.split_once('\t') {
            let oid = meta.split(' ').nth(2).unwrap_or("");
            if forbidden(oid, path) {
                found.push(path.to_string());
            }
        }
    }

    let history = git_out(
        repo_root,
        &[
            "log",
            "--format=%x01%h",
            "--raw",
            "-z",
            "-m",
            "--root",
            "--no-abbrev",
            "--no-renames",
            "--no-show-signature",
            commit,
            "--not",
            "--remotes=origin",
        ],
    )?;
    let mut in_commit = "";
    let mut tokens = history.split('\0').map(|t| t.trim_start_matches('\n'));
    while let Some(token) = tokens.next() {
        if let Some(hash) = token.strip_prefix('\u{1}') {
            in_commit = hash.trim();
        } else if let Some(meta) = token.strip_prefix(':') {
            let path = tokens.next().unwrap_or("");
            let fields: Vec<&str> = meta.split(' ').collect();
            let deleted = fields.get(4) == Some(&"D");
            let known = found
                .iter()
                .any(|f| f == path || f.starts_with(&format!("{path} (")));
            if !deleted && !known && forbidden(fields.get(3).unwrap_or(&""), path) {
                let short = &in_commit[..in_commit.len().min(7)];
                found.push(format!("{path} (in earlier commit {short})"));
            }
        }
    }
    Ok(found)
}

/// How a workflow file can be started for a branch: by pushing it, or by hand.
#[derive(Debug, PartialEq)]
struct Triggers {
    push: bool,
    manual: bool,
}

fn workflow_triggers(text: &str, branch: &str) -> Triggers {
    let yaml: Value = serde_norway::from_str(text).unwrap_or(Value::Null);
    let on = yaml.get("on").cloned().unwrap_or(Value::Null);
    let has = |event: &str| match &on {
        Value::String(s) => s == event,
        Value::Sequence(list) => list.iter().any(|v| v.as_str() == Some(event)),
        Value::Mapping(map) => map.contains_key(event),
        _ => false,
    };
    let filter = on.get("push");
    let push = has("push")
        && match filter.and_then(|p| p.get("branches")) {
            // Leave patterns to GitHub; a plain list is easy to decide here.
            Some(Value::Sequence(list)) => list
                .iter()
                .filter_map(|v| v.as_str())
                .any(|b| b == branch || b.contains(['*', '?', '[', '+', '!'])),
            _ => filter.and_then(|p| p.get("tags")).is_none(),
        };
    Triggers {
        push,
        manual: has("workflow_dispatch"),
    }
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
    let wf = workflow.unwrap_or(if push_main {
        &cfg.deploy.workflow
    } else {
        &cfg.deploy.verify_workflow
    });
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
        let branch = git_out(root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        let (branch, main) = (branch.trim(), &cfg.deploy.main_branch);
        if branch != main {
            warn(&format!(
                "You are on '{branch}', not '{main}'. Its commits go to origin/{main} and into the release."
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
                "Refusing to push signing material or secret files:\n  {}\nRemove them from the commits listed too; deleting a file later still publishes it.",
                forbidden.join("\n  ")
            ),
            2,
        ));
    }

    let top = PathBuf::from(git_out(root, &["rev-parse", "--show-toplevel"])?.trim());
    let wf_text =
        std::fs::read_to_string(top.join(".github/workflows").join(wf)).map_err(|_| {
            ForgeError::new(format!(
                "Workflow .github/workflows/{wf} does not exist. Create it with `iosforge adopt --with-workflows`, or name another with --workflow."
            ))
        })?;
    let triggers = workflow_triggers(&wf_text, &push_branch);
    if !triggers.push && !triggers.manual {
        return Err(ForgeError::new(format!(
            "Workflow '{wf}' cannot run on '{push_branch}': it has neither a matching push trigger nor workflow_dispatch."
        )));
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

        // Only wait for a run to appear by itself when the push can start one.
        let mut run_id = if triggers.push {
            wait_for_run(root, wf, &sha, &env)
        } else {
            String::new()
        };
        if run_id.is_empty() && triggers.manual {
            info(&format!("Dispatching workflow '{wf}' on {push_branch}..."));
            run_cmd(
                "gh",
                &["workflow", "run", wf, "--ref", &push_branch],
                Some(root),
                Some(&env),
                true,
                true,
                None,
            )?;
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
            let conclusion = run_cmd(
                "gh",
                &[
                    "run",
                    "view",
                    &run_id,
                    "--json",
                    "conclusion",
                    "--jq",
                    ".conclusion",
                ],
                Some(root),
                Some(&env),
                true,
                false,
                None,
            );
            if conclusion.is_ok_and(|c| c.stdout.trim() == "skipped") {
                return Err(ForgeError::new(format!(
                    "Workflow '{wf}' skipped all its jobs on '{push_branch}', so nothing was tested. It probably runs only on another branch."
                )));
            }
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

    fn test_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-b", "main"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "user.name", "Test User"]);
    }

    fn commit(dir: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-m", "x"]);
    }

    #[test]
    fn guard_finds_every_kind_of_secret_file() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        test_repo(&repo);
        commit(
            &repo,
            &[
                ("ios/project.yml", "name: App\n"),
                ("clé.p12", "x"),
                ("KEY.P8", "x"),
                (".env.production", "x"),
                ("development.key", "-----BEGIN PRIVATE KEY-----\n"),
                (".env.example", "x"),
                ("slides.key", "a Keynote file"),
                ("ca.pem", "-----BEGIN CERTIFICATE-----\n"),
            ],
        );
        let mut found = find_forbidden_files(&repo.join("ios"), "HEAD").unwrap();
        found.sort();
        assert_eq!(
            found,
            [".env.production", "KEY.P8", "clé.p12", "development.key"]
        );
    }

    #[test]
    fn guard_finds_deleted_secrets_until_origin_has_them() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        test_repo(&repo);
        commit(&repo, &[("a", "1"), ("AuthKey_X.p8", "x")]);
        git(&repo, &["rm", "AuthKey_X.p8"]);
        commit(&repo, &[("a", "2")]);
        let found = find_forbidden_files(&repo, "HEAD").unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].starts_with("AuthKey_X.p8 (in earlier commit "));

        // Already published history cannot be protected by refusing this push.
        git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        commit(&repo, &[("a", "3")]);
        assert!(find_forbidden_files(&repo, "HEAD").unwrap().is_empty());
    }

    #[test]
    fn workflow_triggers_decide_whether_a_push_starts_a_run() {
        let check = |text: &str, push, manual| {
            let found = workflow_triggers(text, "ci/verify-1");
            assert_eq!(found, Triggers { push, manual }, "{text}");
        };
        check("on: push", true, false);
        check("on: [push, workflow_dispatch]", true, true);
        check("on:\n  workflow_dispatch:\n", false, true);
        check(
            "on:\n  push:\n    branches: [main]\n  workflow_dispatch:\n",
            false,
            true,
        );
        check("on:\n  push:\n    branches: ['ci/**']\n", true, false);
        check("on:\n  push:\n    tags: ['v*']\n", false, false);
    }

    #[test]
    fn default_workflow_depends_on_main() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        test_repo(&repo);
        commit(
            &repo,
            &[(".github/workflows/ci-macos.yml", "on: workflow_dispatch\n")],
        );
        let paths = ForgePaths {
            home: tmp.path().join("h"),
            state: tmp.path().join("s"),
            signing_dir: tmp.path().join("k"),
        };
        let cfg = crate::config::detect_project_config(&repo);
        assert_eq!(run_deploy(&cfg, &paths, None, false, true).unwrap(), 0);
        let err = run_deploy(&cfg, &paths, None, true, true).unwrap_err();
        assert!(err.to_string().contains("deploy.yml does not exist"));
    }
}
