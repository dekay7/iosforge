//! State and streaming job runner behind the web interface (`web.rs`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{load_project_config, ProjectConfig, CONFIG_FILENAME};
use crate::deploy::find_forbidden_files;
use crate::doctor::run_doctor;
use crate::error::{ForgeError, Result};
use crate::paths::{detect_host, ForgePaths};
use crate::scaffold::{adopt_project, init_project};
use crate::signing::{
    get_signing_status, request_certificate, store_asc_credentials, store_certificate,
};
use crate::update;
use crate::util::{expand_tilde, run_cmd};
use crate::watcher::get_watch_status;
use crate::VERSION;

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobEvent {
    #[serde(rename = "type")]
    pub event_type: String, // "line" | "done"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobPublic {
    pub id: String,
    pub action: String,
    pub label: String,
    pub project_dir: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub started_at: f64,
    pub finished_at: Option<f64>,
    pub duration_s: f64,
    pub line_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct StageRecord {
    pub status: String,
    pub finished_at: f64,
    pub duration_s: f64,
}

struct JobInner {
    id: String,
    action: String,
    label: String,
    project_dir: String,
    status: String,
    exit_code: Option<i32>,
    started_at: f64,
    finished_at: Option<f64>,
    lines: Vec<String>,
    child_pid: Option<u32>,
    subscribers: Vec<Sender<JobEvent>>,
}

impl JobInner {
    fn to_public(&self) -> JobPublic {
        let end = self.finished_at.unwrap_or_else(now_secs);
        JobPublic {
            id: self.id.clone(),
            action: self.action.clone(),
            label: self.label.clone(),
            project_dir: self.project_dir.clone(),
            status: self.status.clone(),
            exit_code: self.exit_code,
            started_at: self.started_at,
            finished_at: self.finished_at,
            duration_s: ((end - self.started_at) * 100.0).round() / 100.0,
            line_count: self.lines.len(),
        }
    }

    fn emit(&mut self, ev: JobEvent) {
        if ev.event_type == "line" {
            if let Some(ref text) = ev.text {
                self.lines.push(text.clone());
                if self.lines.len() > 4000 {
                    let drain_n = self.lines.len() - 3000;
                    self.lines.drain(0..drain_n);
                }
            }
        }
        self.subscribers.retain(|tx| tx.send(ev.clone()).is_ok());
    }
}

type JobHandle = Arc<Mutex<JobInner>>;

pub struct ForgeUIState {
    pub paths: ForgePaths,
    pub cli_exe: PathBuf,
    inner: Mutex<UIInner>,
}

struct UIInner {
    active_project: String,
    known_projects: Vec<String>,
    jobs: HashMap<String, JobHandle>,
    current_job_id: Option<String>,
    stage_status: HashMap<String, HashMap<String, StageRecord>>,
}

impl ForgeUIState {
    pub fn new(
        paths: ForgePaths,
        initial_project: Option<&Path>,
        cli_exe: Option<PathBuf>,
    ) -> Arc<Self> {
        let projects_file = paths.state.join("ui-projects.json");
        let mut known = load_known_projects(&projects_file);
        for p in discover_projects() {
            if !known.contains(&p) {
                known.push(p);
            }
        }

        let mut active = String::new();
        if let Some(init) = initial_project {
            if init.is_dir() {
                let resolved = crate::util::canonicalize(init)
                    .unwrap_or_else(|_| init.to_path_buf())
                    .to_string_lossy()
                    .to_string();
                if looks_like_project(init) || init.join(".git").exists() {
                    active = resolved.clone();
                    if !known.contains(&resolved) {
                        known.insert(0, resolved);
                    }
                }
            }
        }
        if active.is_empty() {
            if let Some(first) = known.first() {
                active = first.clone();
            }
        }
        save_known_projects(&projects_file, &known);

        let exe = cli_exe
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| PathBuf::from("iosforge"));

        Arc::new(Self {
            paths,
            cli_exe: exe,
            inner: Mutex::new(UIInner {
                active_project: active,
                known_projects: known,
                jobs: HashMap::new(),
                current_job_id: None,
                stage_status: HashMap::new(),
            }),
        })
    }

    pub fn select_project(&self, path_str: &str) -> Result<String> {
        let target = expand_tilde(path_str.trim());
        if !target.is_dir() {
            return Err(ForgeError::new(format!(
                "Directory does not exist: {}",
                target.display()
            )));
        }
        let resolved = crate::util::canonicalize(&target)
            .unwrap_or(target)
            .to_string_lossy()
            .to_string();

        let mut g = self.inner.lock().unwrap();
        g.active_project = resolved.clone();
        if !g.known_projects.contains(&resolved) {
            g.known_projects.insert(0, resolved.clone());
        }
        save_known_projects(
            &self.paths.state.join("ui-projects.json"),
            &g.known_projects,
        );
        Ok(resolved)
    }

    pub fn active_project_path(&self) -> Option<PathBuf> {
        let g = self.inner.lock().unwrap();
        if g.active_project.is_empty() {
            None
        } else {
            let p = PathBuf::from(&g.active_project);
            if p.is_dir() {
                Some(p)
            } else {
                None
            }
        }
    }

    pub fn active_config(&self) -> Option<ProjectConfig> {
        let p = self.active_project_path()?;
        load_project_config(Some(&p), false).ok()
    }

    pub fn state_json(&self) -> Value {
        let g = self.inner.lock().unwrap();
        let projects: Vec<Value> = g
            .known_projects
            .iter()
            .filter_map(|p| {
                let path = Path::new(p);
                if !path.is_dir() {
                    return None;
                }
                let name = load_project_config(Some(path), false)
                    .map(|c| c.name)
                    .unwrap_or_else(|_| {
                        path.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Project")
                            .to_string()
                    });
                Some(json!({ "path": p, "name": name }))
            })
            .collect();

        let current_job = g
            .current_job_id
            .as_ref()
            .and_then(|id| g.jobs.get(id))
            .map(|h| h.lock().unwrap().to_public());

        json!({
            "version": VERSION,
            "host": detect_host(),
            "active_project": g.active_project,
            "projects": projects,
            "current_job": current_job,
        })
    }

    pub fn project_json(&self) -> Value {
        let Some(cfg) = self.active_config() else {
            return json!({ "configured": false, "project": Value::Null });
        };

        let git = git_summary(&cfg.root);
        let branches = get_watch_status(&cfg, &self.paths);
        let stages = {
            let g = self.inner.lock().unwrap();
            g.stage_status
                .get(&cfg.root.to_string_lossy().to_string())
                .cloned()
                .unwrap_or_default()
        };

        let spec = if cfg.build.project_spec.is_empty() {
            "project.yml"
        } else {
            &cfg.build.project_spec
        };

        json!({
            "configured": cfg.config_path.is_some(),
            "has_project_yml": cfg.root.join(spec).is_file(),
            "project": {
                "root": cfg.root.to_string_lossy(),
                "name": cfg.name,
                "bundle_id": cfg.bundle_id,
                "scheme": cfg.effective_scheme(),
                "app_name": cfg.effective_app_name(),
                "swift_packages": cfg.check.swift_packages,
                "check_commands": cfg.check.commands,
                "device_name": cfg.sim.device_name,
                "device_model": cfg.sim.device_model,
                "watch_app": cfg.watch_app_name(),
                "watch_scheme": cfg.watchos.scheme,
                "watch_device_name": cfg.watch_device_name(),
                "test_bundles": cfg.sim.test_bundles,
                "package_test_targets": cfg.sim.package_test_targets,
                "ui_test_command": cfg.sim.ui_test_command,
                "workflow": cfg.deploy.workflow,
                "main_branch": cfg.deploy.main_branch,
                "team_id": cfg.deploy.team_id,
                "signing_cn": cfg.deploy.signing_cn,
            },
            "git": git,
            "branches": branches,
            "stages": stages,
        })
    }

    pub fn doctor_json(&self) -> Value {
        let proj = self.active_project_path();
        let checks = run_doctor(&self.paths, proj.as_deref());
        json!({ "checks": checks })
    }

    pub fn update_json(&self) -> Value {
        serde_json::to_value(update::check(&self.paths, &self.cli_exe, false)).unwrap_or(json!({}))
    }

    pub fn signing_status_json(&self) -> Value {
        let Some(cfg) = self.active_config() else {
            return json!({
                "local_key": false,
                "local_key_path": "",
                "gh_available": false,
                "secrets": []
            });
        };
        serde_json::to_value(get_signing_status(&cfg, &self.paths, None)).unwrap_or(json!({}))
    }

    pub fn sim_status_json(&self) -> Value {
        let installed = self.paths.find_tool("x86sim").is_some();
        let hub_running = TcpStream::connect_timeout(
            &"127.0.0.1:7380".parse().unwrap(),
            Duration::from_millis(250),
        )
        .is_ok();
        let mut devices = Vec::new();
        if installed {
            let (prog, prefix) = self.paths.tool_cmd("x86sim");
            let mut args: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
            args.extend(["device", "list"]);
            if let Ok(out) = run_cmd(
                &prog,
                &args,
                None,
                Some(&self.paths.build_env()),
                true,
                false,
                None,
            ) {
                if out.success() {
                    devices = out
                        .stdout
                        .lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect();
                }
            }
        }
        let ss_path = self.paths.state.join("ui-screenshot.png");
        json!({
            "installed": installed,
            "hub_running": hub_running,
            "hub_url": "http://127.0.0.1:7380",
            "devices": devices,
            "has_screenshot": ss_path.is_file(),
        })
    }

    pub fn capture_screenshot(&self, capture: bool) -> Result<Vec<u8>> {
        let ss_path = self.paths.state.join("ui-screenshot.png");
        if capture {
            if let Some(cfg) = self.active_config() {
                if self.paths.find_tool("x86sim").is_some() {
                    if let Some(parent) = ss_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let (prog, prefix) = self.paths.tool_cmd("x86sim");
                    let ss_s = ss_path.to_string_lossy().to_string();
                    let mut args: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
                    args.extend(["--phone", &cfg.sim.device_name, "screenshot", &ss_s]);
                    let _ = run_cmd(
                        &prog,
                        &args,
                        None,
                        Some(&self.paths.build_env()),
                        true,
                        false,
                        None,
                    );
                }
            }
        }
        if !ss_path.is_file() {
            return Err(ForgeError::with_code(
                "No simulator screenshot available",
                404,
            ));
        }
        Ok(std::fs::read(&ss_path)?)
    }

    pub fn init_project_api(&self, payload: &Value) -> Result<Value> {
        let path_str = payload
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if path_str.is_empty() {
            return Err(ForgeError::new("Project path is required."));
        }
        let name = payload
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let bundle_id = payload
            .get("bundle_id")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let team_id = payload
            .get("team_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let cfg = init_project(&expand_tilde(path_str), name, bundle_id, team_id, false)?;
        let active = self.select_project(&cfg.root.to_string_lossy())?;
        Ok(json!({ "active_project": active, "name": cfg.name }))
    }

    pub fn adopt_project_api(&self, payload: &Value) -> Result<Value> {
        let path_str = payload
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if path_str.is_empty() {
            return Err(ForgeError::new("Directory path is required."));
        }
        let with_wf = payload
            .get("with_workflows")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let team_id = payload
            .get("team_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let cfg = adopt_project(&expand_tilde(path_str), with_wf, team_id, false)?;
        let active = self.select_project(&cfg.root.to_string_lossy())?;
        Ok(json!({ "active_project": active, "name": cfg.name }))
    }

    pub fn signing_request_api(&self, payload: &Value) -> Result<Value> {
        let cfg = self
            .active_config()
            .ok_or_else(|| ForgeError::new("Select a project first."))?;
        let cn = payload
            .get("cn")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let (key, csr) = request_certificate(&cfg, &self.paths, cn)?;
        Ok(json!({
            "key_path": key.to_string_lossy(),
            "csr_path": csr.to_string_lossy(),
        }))
    }

    pub fn signing_store_api(&self, payload: &Value) -> Result<Value> {
        let cfg = self
            .active_config()
            .ok_or_else(|| ForgeError::new("Select a project first."))?;
        let cer = payload
            .get("cer_path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if cer.is_empty() {
            return Err(ForgeError::new("Path to development.cer is required."));
        }
        store_certificate(&cfg, &self.paths, &expand_tilde(cer), None)?;
        Ok(json!({ "ok": true }))
    }

    pub fn signing_asc_api(&self, payload: &Value) -> Result<Value> {
        let cfg = self
            .active_config()
            .ok_or_else(|| ForgeError::new("Select a project first."))?;
        let key_id = payload
            .get("key_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let issuer_id = payload
            .get("issuer_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let p8 = payload
            .get("p8_path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if key_id.is_empty() || issuer_id.is_empty() || p8.is_empty() {
            return Err(ForgeError::new(
                "Key ID, Issuer ID, and .p8 file path are all required.",
            ));
        }
        store_asc_credentials(
            &cfg,
            &self.paths,
            key_id,
            issuer_id,
            &expand_tilde(p8),
            None,
        )?;
        Ok(json!({ "ok": true }))
    }

    pub fn start_job(self: &Arc<Self>, action: &str, payload: &Value) -> Result<JobPublic> {
        let (job, cmd_args, stage_key, pub_info) = {
            let mut g = self.inner.lock().unwrap();
            if let Some(ref cur_id) = g.current_job_id {
                if let Some(cur) = g.jobs.get(cur_id) {
                    if cur.lock().unwrap().status == "running" {
                        return Err(ForgeError::new(
                            "Another task is already running. Stop it or wait for it to finish.",
                        ));
                    }
                }
            }

            let proj_dir = payload
                .get("project_dir")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| g.active_project.clone());

            let (cmd_args, label, stage_key) =
                build_job_args(&self.paths, action, payload, &proj_dir)?;
            let id = random_token()[..12].to_string();
            let job = Arc::new(Mutex::new(JobInner {
                id: id.clone(),
                action: action.to_string(),
                label,
                project_dir: proj_dir,
                status: "running".to_string(),
                exit_code: None,
                started_at: now_secs(),
                finished_at: None,
                lines: Vec::new(),
                child_pid: None,
                subscribers: Vec::new(),
            }));
            let pub_info = job.lock().unwrap().to_public();
            g.jobs.insert(id.clone(), Arc::clone(&job));
            g.current_job_id = Some(id);
            (job, cmd_args, stage_key, pub_info)
        };

        let state_ref = Arc::clone(self);
        std::thread::spawn(move || {
            run_job_thread(state_ref, job, cmd_args, stage_key);
        });

        Ok(pub_info)
    }

    pub fn cancel_job(&self, job_id: &str) -> Result<JobPublic> {
        let job = {
            let g = self.inner.lock().unwrap();
            g.jobs
                .get(job_id)
                .cloned()
                .ok_or_else(|| ForgeError::with_code("Job not found", 404))?
        };
        let pid = {
            let mut j = job.lock().unwrap();
            if j.status != "running" {
                return Ok(j.to_public());
            }
            j.status = "cancelled".to_string();
            j.child_pid
        };
        if let Some(pid) = pid {
            #[cfg(unix)]
            kill_tree(pid);
            #[cfg(windows)]
            {
                let _ = Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .status();
            }
        }
        let mut j = job.lock().unwrap();
        j.emit(JobEvent {
            event_type: "line".to_string(),
            text: Some("Cancelled by user.".to_string()),
            status: None,
            exit_code: None,
        });
        Ok(j.to_public())
    }

    pub fn job_snapshot(&self, job_id: &str) -> Result<Value> {
        let g = self.inner.lock().unwrap();
        let job = g
            .jobs
            .get(job_id)
            .ok_or_else(|| ForgeError::with_code("Job not found", 404))?;
        let j = job.lock().unwrap();
        Ok(json!({ "lines": j.lines, "status": j.status, "exit_code": j.exit_code }))
    }

    pub fn subscribe_job(
        &self,
        job_id: &str,
    ) -> Result<(Vec<String>, String, Option<i32>, Receiver<JobEvent>)> {
        let job = {
            let g = self.inner.lock().unwrap();
            g.jobs
                .get(job_id)
                .cloned()
                .ok_or_else(|| ForgeError::with_code("Job not found", 404))?
        };
        let (tx, rx) = mpsc::channel();
        let mut j = job.lock().unwrap();
        let snapshot = j.lines.clone();
        let status = j.status.clone();
        let code = j.exit_code;
        if status == "running" {
            j.subscribers.push(tx);
        }
        Ok((snapshot, status, code, rx))
    }
}

/// Stop `root` and every descendant. Build tools start children in their own process
/// groups, so signalling one group is not enough. Parent links are read before anything dies.
#[cfg(unix)]
fn kill_tree(root: u32) {
    let mut parents = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        // "pid (name) state ppid ..." where the name may itself contain spaces
        if let Some(ppid) = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u32>().ok())
        {
            parents.push((pid, ppid));
        }
    }
    let mut tree = vec![root];
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i];
        tree.extend(parents.iter().filter(|p| p.1 == parent).map(|p| p.0));
        i += 1;
    }
    let pids: Vec<String> = tree.iter().map(|p| p.to_string()).collect();
    let _ = Command::new("kill")
        .arg("-TERM")
        .args(&pids)
        .stderr(Stdio::null())
        .status();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        let _ = Command::new("kill")
            .arg("-KILL")
            .args(&pids)
            .stderr(Stdio::null())
            .status();
    });
}

fn build_job_args(
    paths: &ForgePaths,
    action: &str,
    payload: &Value,
    proj_dir: &str,
) -> Result<(Vec<String>, String, Option<String>)> {
    let mut args = vec![
        "--home".to_string(),
        paths.home.to_string_lossy().to_string(),
    ];
    if !proj_dir.is_empty() && !matches!(action, "setup" | "setup_xcode" | "sim_hub" | "update") {
        args.push("-C".to_string());
        args.push(proj_dir.to_string());
    }

    match action {
        "check" => {
            args.push("check".to_string());
            Ok((
                args,
                "Check (Core and Guards)".to_string(),
                Some("check".to_string()),
            ))
        }
        "build" => {
            let target = payload
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("simulator");
            if !matches!(
                target,
                "simulator" | "device" | "watch-simulator" | "watch-device"
            ) {
                return Err(ForgeError::new("Invalid build target"));
            }
            args.extend(["build".into(), "--target".into(), target.into()]);
            Ok((args, format!("Build ({target})"), Some("build".to_string())))
        }
        "sim_test" => {
            args.extend(["sim".into(), "test".into()]);
            if let Some(only) = payload.get("only_testing").and_then(|v| v.as_str()) {
                let t = only.trim();
                if !t.is_empty() {
                    args.extend(["--only-testing".into(), t.into()]);
                }
            }
            if payload
                .get("keep_running")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                args.push("--keep-running".into());
            }
            Ok((args, "Simulator Tests".to_string(), Some("sim".to_string())))
        }
        "sim_test_watch" => {
            args.extend(["sim".into(), "test-watch".into()]);
            let stage = Some("watch".to_string());
            Ok((args, "Watch Tests".to_string(), stage))
        }
        "sim_start" => {
            args.extend(["sim".into(), "start".into()]);
            Ok((args, "Boot Simulator".to_string(), None))
        }
        "sim_stop" => {
            args.extend(["sim".into(), "stop".into()]);
            Ok((args, "Stop Simulator".to_string(), None))
        }
        "sim_hub" => {
            args.extend(["sim".into(), "hub".into()]);
            Ok((args, "Start Simulator Hub".to_string(), None))
        }
        "sim_setup" => {
            args.extend(["sim".into(), "setup".into()]);
            Ok((args, "Setup Simulator (x86Sim)".to_string(), None))
        }
        "setup" => {
            args.push("setup".into());
            Ok((args, "Install Toolchain".to_string(), None))
        }
        "setup_xcode" => {
            let xip = payload
                .get("xcode_path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if xip.is_empty() {
                return Err(ForgeError::new(
                    "Provide the path to your downloaded Xcode .xip file.",
                ));
            }
            args.extend(["setup".into(), "--xcode".into(), xip.into()]);
            Ok((args, "Install Xcode SDK".to_string(), None))
        }
        "update" => {
            args.push("update".into());
            Ok((args, "Update iosforge".to_string(), None))
        }
        "watch_run" => {
            args.extend(["watch".into(), "run".into()]);
            if payload
                .get("skip_sim")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                args.push("--skip-sim".into());
            }
            Ok((args, "Watch Run".to_string(), None))
        }
        "watch_install" => {
            args.extend(["watch".into(), "install".into()]);
            Ok((args, "Install Watch Timer".to_string(), None))
        }
        // Neither of these ships anything, so they leave the TestFlight stage alone.
        "deploy_dry_run" => {
            args.extend(["deploy".into(), "--main".into(), "--dry-run".into()]);
            Ok((args, "Deploy Dry Run".to_string(), None))
        }
        "deploy_snapshot" => {
            let wf = payload
                .get("workflow")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            args.push("deploy".into());
            if !wf.is_empty() {
                args.extend(["--workflow".into(), wf.into()]);
            }
            Ok((args, "CI Verify".to_string(), None))
        }
        "deploy_main" => {
            args.extend(["deploy".into(), "--main".into()]);
            Ok((
                args,
                "Ship to TestFlight".to_string(),
                Some("deploy".to_string()),
            ))
        }
        _ => Err(ForgeError::new(format!("Unknown action: {action}"))),
    }
}

fn run_job_thread(
    state: Arc<ForgeUIState>,
    job: JobHandle,
    cmd_args: Vec<String>,
    stage_key: Option<String>,
) {
    let emit_line = |text: String| {
        let ev = JobEvent {
            event_type: "line".to_string(),
            text: Some(text),
            status: None,
            exit_code: None,
        };
        job.lock().unwrap().emit(ev);
    };

    emit_line(format!("$ iosforge {}", cmd_args.join(" ")));

    let mut env = state.paths.build_env();
    env.insert("NO_COLOR".to_string(), "1".to_string());

    let mut cmd = Command::new(&state.cli_exe);
    cmd.args(&cmd_args)
        .envs(&env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let rc = match cmd.spawn() {
        Ok(mut child) => {
            job.lock().unwrap().child_pid = Some(child.id());
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();

            let (tx, rx) = mpsc::channel::<String>();
            let mut readers = Vec::new();

            if let Some(out) = stdout {
                let tx1 = tx.clone();
                readers.push(std::thread::spawn(move || {
                    for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
                        let _ = tx1.send(line);
                    }
                }));
            }
            if let Some(err) = stderr {
                let tx2 = tx.clone();
                readers.push(std::thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(|l| l.ok()) {
                        let _ = tx2.send(line);
                    }
                }));
            }
            drop(tx);

            for line in rx {
                emit_line(line);
            }
            for r in readers {
                let _ = r.join();
            }

            child.wait().map(|s| s.code().unwrap_or(1)).unwrap_or(1)
        }
        Err(e) => {
            emit_line(format!(
                "error: failed to start {}: {e}",
                state.cli_exe.display()
            ));
            1
        }
    };

    let (final_status, project_dir, started_at, finished_at) = {
        let mut j = job.lock().unwrap();
        let fin = now_secs();
        j.finished_at = Some(fin);
        j.exit_code = Some(rc);
        if j.status != "cancelled" {
            j.status = if rc == 0 { "passed" } else { "failed" }.to_string();
        }
        (j.status.clone(), j.project_dir.clone(), j.started_at, fin)
    };

    if let Some(stage) = stage_key {
        if !project_dir.is_empty() {
            let mut g = state.inner.lock().unwrap();
            g.stage_status.entry(project_dir).or_default().insert(
                stage,
                StageRecord {
                    status: final_status.clone(),
                    finished_at,
                    duration_s: ((finished_at - started_at) * 100.0).round() / 100.0,
                },
            );
        }
    }

    let done_ev = JobEvent {
        event_type: "done".to_string(),
        text: None,
        status: Some(final_status),
        exit_code: Some(rc),
    };
    let updated = {
        let mut j = job.lock().unwrap();
        j.emit(done_ev);
        j.action == "update" && j.status == "passed"
    };
    // The file on disk is the new version now. Give the page a moment to hear that it worked.
    #[cfg(unix)]
    if updated {
        std::thread::sleep(Duration::from_secs(1));
        let e = update::restart(&state.cli_exe);
        crate::util::warn(&format!(
            "Restart iosforge yourself to finish updating: {e}"
        ));
    }
    #[cfg(not(unix))]
    let _ = updated;
}

fn looks_like_project(path: &Path) -> bool {
    path.join(CONFIG_FILENAME).is_file() || path.join("project.yml").is_file()
}

fn discover_projects() -> Vec<String> {
    let mut found = Vec::new();
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    if let Some(uh) = dirs::home_dir() {
        let pdir = uh.join("projects");
        if let Ok(rd) = std::fs::read_dir(&pdir) {
            let mut dirs: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            candidates.extend(dirs);
        }
    }
    for cand in candidates {
        if looks_like_project(&cand) {
            let resolved = crate::util::canonicalize(&cand)
                .unwrap_or(cand)
                .to_string_lossy()
                .to_string();
            if !found.contains(&resolved) {
                found.push(resolved);
            }
        }
    }
    found
}

fn load_known_projects(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(list) = serde_json::from_str::<Vec<String>>(&text) else {
        return Vec::new();
    };
    list.into_iter().filter(|p| Path::new(p).is_dir()).collect()
}

fn save_known_projects(path: &Path, projects: &[String]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(projects) {
        let _ = std::fs::write(path, text);
    }
}

fn git_summary(root: &Path) -> Value {
    if !root.join(".git").exists() {
        return json!({ "is_git": false });
    }
    let r = root.to_string_lossy().to_string();
    let branch = run_cmd(
        "git",
        &["-C", &r, "rev-parse", "--abbrev-ref", "HEAD"],
        None,
        None,
        true,
        false,
        None,
    )
    .map(|o| o.stdout.trim().to_string())
    .unwrap_or_default();
    let sha = run_cmd(
        "git",
        &["-C", &r, "rev-parse", "--short", "HEAD"],
        None,
        None,
        true,
        false,
        None,
    )
    .map(|o| o.stdout.trim().to_string())
    .unwrap_or_default();
    let subject = run_cmd(
        "git",
        &["-C", &r, "log", "-1", "--pretty=%s"],
        None,
        None,
        true,
        false,
        None,
    )
    .map(|o| o.stdout.trim().to_string())
    .unwrap_or_default();
    let porcelain = run_cmd(
        "git",
        &["-C", &r, "status", "--porcelain"],
        None,
        None,
        true,
        false,
        None,
    )
    .map(|o| o.stdout)
    .unwrap_or_default();
    let dirty_count = porcelain.lines().filter(|l| !l.trim().is_empty()).count();
    let forbidden = if !sha.is_empty() {
        find_forbidden_files(root, "HEAD").unwrap_or_default()
    } else {
        Vec::new()
    };

    json!({
        "is_git": true,
        "branch": if branch.is_empty() { "HEAD" } else { &branch },
        "sha": sha,
        "subject": subject,
        "clean": dirty_count == 0,
        "dirty_count": dirty_count,
        "forbidden_files": forbidden,
    })
}

pub fn open_browser_window(url: &str) {
    let host = detect_host();
    if host.is_wsl {
        let _ = Command::new("cmd.exe")
            .args(["/c", "start", "", url])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        return;
    }
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd")
            .args(["/c", "start", "", url])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        return;
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
            for browser in [
                "chromium",
                "chromium-browser",
                "google-chrome",
                "brave-browser",
                "microsoft-edge",
            ] {
                if Command::new(browser)
                    .args([&format!("--app={url}"), "--window-size=1180,780"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
            let _ = Command::new("xdg-open")
                .arg(url)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn cancel_kills_the_whole_process_tree() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let fake = tmp.path().join("fake-cli");
        std::fs::write(&fake, "#!/bin/sh\nsetsid sleep 60 &\nwait\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = ForgePaths {
            home: tmp.path().join("h"),
            state: tmp.path().join("s"),
            signing_dir: tmp.path().join("k"),
        };
        let state = ForgeUIState::new(paths, None, Some(fake));
        let job = state.start_job("check", &json!({})).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        state.cancel_job(&job.id).unwrap();
        for _ in 0..50 {
            let snap = state.job_snapshot(&job.id).unwrap();
            if !snap["exit_code"].is_null() {
                assert_eq!(snap["status"], "cancelled");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("grandchild kept the job alive after cancel");
    }
}
