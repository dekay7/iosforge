//! Per-project `iosforge.toml` configuration loader, serializer, and auto-detector.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};

pub use crate::detect::detect_project_config;
use crate::error::{ForgeError, Result};
use crate::paths::{
    DEFAULT_DEVICE_MODEL, DEFAULT_IOS_RUNTIME, DEFAULT_WATCHOS_RUNTIME, DEFAULT_WATCH_MODEL,
};

pub const CONFIG_FILENAME: &str = "iosforge.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckConfig {
    #[serde(default)]
    pub swift_packages: Vec<String>,
    #[serde(default)]
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildConfig {
    #[serde(default = "default_project_spec")]
    pub project_spec: String,
    #[serde(default)]
    pub scheme: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub expected_plugins: Vec<String>,
    #[serde(default)]
    pub required_plist_keys: Vec<String>,
}

fn default_project_spec() -> String {
    "project.yml".to_string()
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            project_spec: default_project_spec(),
            scheme: String::new(),
            app_name: String::new(),
            expected_plugins: Vec::new(),
            required_plist_keys: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulatorConfig {
    #[serde(default = "default_device_name")]
    pub device_name: String,
    #[serde(default = "default_device_model")]
    pub device_model: String,
    #[serde(default = "default_ios_runtime")]
    pub ios_runtime: String,
    #[serde(default)]
    pub rig_scheme: String,
    #[serde(default)]
    pub test_bundles: Vec<String>,
    #[serde(default)]
    pub package_test_targets: BTreeMap<String, String>,
    #[serde(default)]
    pub ui_test_command: String,
    #[serde(default)]
    pub rig_spec_override: String,
}

fn default_device_name() -> String {
    "iosforge-iphone".to_string()
}
fn default_device_model() -> String {
    DEFAULT_DEVICE_MODEL.to_string()
}
fn default_ios_runtime() -> String {
    DEFAULT_IOS_RUNTIME.to_string()
}

impl Default for SimulatorConfig {
    fn default() -> Self {
        Self {
            device_name: default_device_name(),
            device_model: default_device_model(),
            ios_runtime: default_ios_runtime(),
            rig_scheme: String::new(),
            test_bundles: Vec::new(),
            package_test_targets: BTreeMap::new(),
            ui_test_command: String::new(),
            rig_spec_override: String::new(),
        }
    }
}

/// The project's Apple Watch app. `[watch]` was taken: it is the commit watcher.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchosConfig {
    /// Scheme that builds the Watch app alone. Empty means the project has no Watch app.
    #[serde(default)]
    pub scheme: String,
    /// Default: the scheme's name.
    #[serde(default)]
    pub app_name: String,
    /// Default: the simulated iPhone's name with `-watch` added.
    #[serde(default)]
    pub device_name: String,
    #[serde(default = "default_watch_model")]
    pub device_model: String,
    #[serde(default = "default_watchos_runtime")]
    pub runtime: String,
    /// Command run after both apps launched, with {phone}, {watch}, {app}, {watch_app} and {out}.
    #[serde(default)]
    pub test_command: String,
}

fn default_watch_model() -> String {
    DEFAULT_WATCH_MODEL.to_string()
}
fn default_watchos_runtime() -> String {
    DEFAULT_WATCHOS_RUNTIME.to_string()
}

impl Default for WatchosConfig {
    fn default() -> Self {
        Self {
            scheme: String::new(),
            app_name: String::new(),
            device_name: String::new(),
            device_model: default_watch_model(),
            runtime: default_watchos_runtime(),
            test_command: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchConfig {
    #[serde(default)]
    pub watch_paths: Vec<String>,
    #[serde(default = "default_interval")]
    pub interval: String,
}

fn default_interval() -> String {
    "2min".to_string()
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            watch_paths: Vec::new(),
            interval: default_interval(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeployConfig {
    #[serde(default = "default_workflow")]
    pub workflow: String,
    /// Workflow `iosforge deploy` runs on a snapshot branch when `--main` is not given.
    #[serde(default = "default_verify_workflow")]
    pub verify_workflow: String,
    #[serde(default = "default_export_options")]
    pub export_options: String,
    #[serde(default = "default_main_branch")]
    pub main_branch: String,
    #[serde(default)]
    pub team_id: String,
    #[serde(default)]
    pub signing_cn: String,
}

fn default_workflow() -> String {
    "deploy.yml".to_string()
}
fn default_verify_workflow() -> String {
    "ci-macos.yml".to_string()
}
fn default_export_options() -> String {
    "scripts/ExportOptions.plist".to_string()
}
fn default_main_branch() -> String {
    "main".to_string()
}

impl Default for DeployConfig {
    fn default() -> Self {
        Self {
            workflow: default_workflow(),
            verify_workflow: default_verify_workflow(),
            export_options: default_export_options(),
            main_branch: default_main_branch(),
            team_id: String::new(),
            signing_cn: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProjectConfig {
    pub root: PathBuf,
    pub name: String,
    pub bundle_id: String,
    pub config_path: Option<PathBuf>,
    pub check: CheckConfig,
    pub build: BuildConfig,
    pub sim: SimulatorConfig,
    pub watchos: WatchosConfig,
    pub watch: WatchConfig,
    pub deploy: DeployConfig,
}

impl ProjectConfig {
    pub fn has_watch_app(&self) -> bool {
        !self.watchos.scheme.is_empty()
    }

    pub fn watch_app_name(&self) -> &str {
        if self.watchos.app_name.is_empty() {
            &self.watchos.scheme
        } else {
            &self.watchos.app_name
        }
    }

    pub fn watch_device_name(&self) -> String {
        if self.watchos.device_name.is_empty() {
            format!("{}-watch", self.sim.device_name)
        } else {
            self.watchos.device_name.clone()
        }
    }

    pub fn effective_scheme(&self) -> &str {
        if self.build.scheme.is_empty() {
            &self.name
        } else {
            &self.build.scheme
        }
    }

    pub fn effective_app_name(&self) -> &str {
        if self.build.app_name.is_empty() {
            &self.name
        } else {
            &self.build.app_name
        }
    }

    pub fn effective_rig_scheme(&self) -> String {
        if self.sim.rig_scheme.is_empty() {
            format!("{}Rig", self.effective_scheme())
        } else {
            self.sim.rig_scheme.clone()
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawToml {
    #[serde(default)]
    project: RawProject,
    #[serde(default)]
    check: CheckConfig,
    #[serde(default)]
    build: BuildConfig,
    #[serde(default)]
    simulator: SimulatorConfig,
    #[serde(default)]
    watchos: WatchosConfig,
    #[serde(default)]
    watch: WatchConfig,
    #[serde(default)]
    deploy: DeployConfig,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProject {
    #[serde(default)]
    name: String,
    #[serde(default)]
    bundle_id: String,
}

pub fn slugify(raw: &str) -> String {
    let re = Regex::new(r"[^a-z0-9-]+").unwrap();
    let lowered = raw.to_lowercase();
    let s = re.replace_all(&lowered, "-");
    let trimmed = s.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "iosforge-iphone".to_string()
    } else {
        trimmed
    }
}

/// Folder name for a project's saved state. Two projects may share a name, but not a location.
pub fn project_key(cfg: &ProjectConfig) -> String {
    let hash = crate::util::sha256_hex(cfg.root.to_string_lossy().as_bytes());
    format!("{}-{}", slugify(&cfg.name), &hash[..8])
}

pub fn find_project_root(start: Option<&Path>) -> PathBuf {
    let cur = start
        .map(|p| p.to_path_buf())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let cur = crate::util::canonicalize(&cur).unwrap_or(cur);

    for anc in cur.ancestors() {
        if anc.join(CONFIG_FILENAME).is_file() {
            return anc.to_path_buf();
        }
    }
    for anc in cur.ancestors() {
        if anc.join("project.yml").is_file() || anc.join(".git").exists() {
            return anc.to_path_buf();
        }
    }
    cur
}

pub fn load_project_config(start: Option<&Path>, require_file: bool) -> Result<ProjectConfig> {
    let root = find_project_root(start);
    let cfg_path = root.join(CONFIG_FILENAME);
    if !cfg_path.is_file() {
        if require_file {
            return Err(ForgeError::new(format!(
                "No {CONFIG_FILENAME} found in {}. Run `iosforge init` or `iosforge adopt` first.",
                root.display()
            )));
        }
        return Ok(detect_project_config(&root));
    }

    let text = std::fs::read_to_string(&cfg_path)?;
    let raw: RawToml = toml::from_str(&text)
        .map_err(|e| ForgeError::new(format!("Invalid TOML in {}: {e}", cfg_path.display())))?;

    let name = if raw.project.name.is_empty() {
        root.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_string()
    } else {
        raw.project.name
    };

    let mut build = raw.build;
    if build.scheme.is_empty() {
        build.scheme = name.clone();
    }
    if build.app_name.is_empty() {
        build.app_name = name.clone();
    }

    let mut sim = raw.simulator;
    if sim.device_name.is_empty() {
        sim.device_name = slugify(&name);
    }
    if sim.rig_scheme.is_empty() {
        sim.rig_scheme = format!("{}Rig", build.scheme);
    }

    let mut deploy = raw.deploy;
    if deploy.signing_cn.is_empty() {
        deploy.signing_cn = format!("{name} CI");
    }

    Ok(ProjectConfig {
        root,
        name,
        bundle_id: raw.project.bundle_id,
        config_path: Some(cfg_path),
        check: raw.check,
        build,
        sim,
        watchos: raw.watchos,
        watch: raw.watch,
        deploy,
    })
}

fn toml_str(val: &str) -> String {
    let escaped = val.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn toml_list(items: &[String]) -> String {
    let inner = items
        .iter()
        .map(|s| toml_str(s))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

pub fn render_config_toml(cfg: &ProjectConfig) -> String {
    let mut lines = vec![
        "# iosforge project configuration".to_string(),
        "# Docs: https://github.com/dekay7/iosforge".to_string(),
        String::new(),
        "[project]".to_string(),
        format!("name = {}", toml_str(&cfg.name)),
        format!("bundle_id = {}", toml_str(&cfg.bundle_id)),
        String::new(),
        "[check]".to_string(),
        format!("swift_packages = {}", toml_list(&cfg.check.swift_packages)),
        format!("commands = {}", toml_list(&cfg.check.commands)),
        String::new(),
        "[build]".to_string(),
        format!("project_spec = {}", toml_str(&cfg.build.project_spec)),
        format!("scheme = {}", toml_str(cfg.effective_scheme())),
        format!("app_name = {}", toml_str(cfg.effective_app_name())),
        format!(
            "expected_plugins = {}",
            toml_list(&cfg.build.expected_plugins)
        ),
        format!(
            "required_plist_keys = {}",
            toml_list(&cfg.build.required_plist_keys)
        ),
        String::new(),
        "[simulator]".to_string(),
        format!("device_name = {}", toml_str(&cfg.sim.device_name)),
        format!("device_model = {}", toml_str(&cfg.sim.device_model)),
        format!("ios_runtime = {}", toml_str(&cfg.sim.ios_runtime)),
        format!("rig_scheme = {}", toml_str(&cfg.effective_rig_scheme())),
        format!("test_bundles = {}", toml_list(&cfg.sim.test_bundles)),
    ];

    if !cfg.sim.ui_test_command.is_empty() {
        lines.push(format!(
            "ui_test_command = {}",
            toml_str(&cfg.sim.ui_test_command)
        ));
    }
    if !cfg.sim.rig_spec_override.is_empty() {
        lines.push(format!(
            "rig_spec_override = {}",
            toml_str(&cfg.sim.rig_spec_override)
        ));
    }
    if !cfg.sim.package_test_targets.is_empty() {
        lines.push(String::new());
        lines.push("[simulator.package_test_targets]".to_string());
        for (k, v) in &cfg.sim.package_test_targets {
            lines.push(format!("{} = {}", toml_str(k), toml_str(v)));
        }
    }

    if cfg.has_watch_app() {
        lines.extend([
            String::new(),
            "[watchos]".to_string(),
            format!("scheme = {}", toml_str(&cfg.watchos.scheme)),
            format!("app_name = {}", toml_str(cfg.watch_app_name())),
            format!("device_name = {}", toml_str(&cfg.watch_device_name())),
            format!("device_model = {}", toml_str(&cfg.watchos.device_model)),
            format!("runtime = {}", toml_str(&cfg.watchos.runtime)),
        ]);
        if !cfg.watchos.test_command.is_empty() {
            lines.push(format!(
                "test_command = {}",
                toml_str(&cfg.watchos.test_command)
            ));
        }
    }

    lines.extend([
        String::new(),
        "[watch]".to_string(),
        format!("watch_paths = {}", toml_list(&cfg.watch.watch_paths)),
        format!("interval = {}", toml_str(&cfg.watch.interval)),
        String::new(),
        "[deploy]".to_string(),
        format!("workflow = {}", toml_str(&cfg.deploy.workflow)),
        format!(
            "verify_workflow = {}",
            toml_str(&cfg.deploy.verify_workflow)
        ),
        format!("export_options = {}", toml_str(&cfg.deploy.export_options)),
        format!("main_branch = {}", toml_str(&cfg.deploy.main_branch)),
        format!("team_id = {}", toml_str(&cfg.deploy.team_id)),
        format!("signing_cn = {}", toml_str(&cfg.deploy.signing_cn)),
        String::new(),
    ]);

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_toml_config() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = detect_project_config(tmp.path());
        cfg.name = "DemoApp".into();
        cfg.bundle_id = "org.example.demo".into();
        cfg.check.swift_packages = vec!["Packages/DemoCore".into()];
        cfg.check.commands = vec!["echo ok".into()];
        cfg.sim.test_bundles = vec!["DemoTests".into()];
        cfg.sim.package_test_targets.insert(
            "DemoSharedTests".into(),
            "Packages/DemoShared/Tests/DemoSharedTests".into(),
        );
        cfg.deploy.team_id = "ABCDE12345".into();
        cfg.sim.device_name = "demo".into();
        assert!(!render_config_toml(&cfg).contains("[watchos]"));
        cfg.watchos.scheme = "DemoWatch".into();
        cfg.watchos.test_command = "check {watch}".into();

        std::fs::write(tmp.path().join(CONFIG_FILENAME), render_config_toml(&cfg)).unwrap();
        let loaded = load_project_config(Some(tmp.path()), true).unwrap();

        assert_eq!(loaded.name, "DemoApp");
        assert_eq!(loaded.bundle_id, "org.example.demo");
        assert_eq!(loaded.check.swift_packages, vec!["Packages/DemoCore"]);
        assert_eq!(loaded.check.commands, vec!["echo ok"]);
        assert_eq!(loaded.sim.test_bundles, vec!["DemoTests"]);
        assert_eq!(
            loaded
                .sim
                .package_test_targets
                .get("DemoSharedTests")
                .map(|s| s.as_str()),
            Some("Packages/DemoShared/Tests/DemoSharedTests")
        );
        assert_eq!(loaded.deploy.team_id, "ABCDE12345");
        assert_eq!(loaded.watch_app_name(), "DemoWatch");
        assert_eq!(loaded.watch_device_name(), "demo-watch");
        assert_eq!(loaded.watchos.test_command, "check {watch}");
    }

    #[test]
    fn autodetect_from_project_yml_and_packages() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("project.yml"),
            "name: SkyApp\nsettings:\n  base:\n    DEVELOPMENT_TEAM: ABCDE12345\ntargets:\n  SkyApp:\n    settings:\n      base:\n        PRODUCT_BUNDLE_IDENTIFIER: com.sky.app\n  SkyAppTests:\n    type: bundle.unit-test\n",
        )
        .unwrap();
        let pkg = tmp.path().join("Packages/SkyCore");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("Package.swift"),
            "// swift-tools-version: 6.0\nlet p = Package(name: \"SkyCore\")\n",
        )
        .unwrap();
        std::fs::create_dir_all(pkg.join("Tests/SkyCoreTests")).unwrap();
        std::fs::write(pkg.join("Tests/SkyCoreTests/T.swift"), "import XCTest\n").unwrap();
        let ios_pkg = tmp.path().join("Packages/SkyUI");
        std::fs::create_dir_all(&ios_pkg).unwrap();
        std::fs::write(ios_pkg.join("Package.swift"), "platforms: [.iOS(.v18)]\n").unwrap();

        let cfg = detect_project_config(tmp.path());
        assert_eq!(cfg.name, "SkyApp");
        assert_eq!(cfg.bundle_id, "com.sky.app");
        assert_eq!(cfg.deploy.team_id, "ABCDE12345");
        assert_eq!(cfg.sim.test_bundles, vec!["SkyAppTests"]);
        assert_eq!(cfg.check.swift_packages, vec!["Packages/SkyCore"]);
    }

    #[test]
    fn misspelled_settings_are_errors() {
        let tmp = tempfile::tempdir().unwrap();
        for text in ["[checks]\n", "[check]\ncomands = []\n"] {
            std::fs::write(tmp.path().join(CONFIG_FILENAME), text).unwrap();
            let err = load_project_config(Some(tmp.path()), true).unwrap_err();
            assert!(err.to_string().contains("unknown field"), "{err}");
        }
    }

    #[test]
    fn invalid_toml_returns_error() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(CONFIG_FILENAME), "[project\nbroken = ").unwrap();
        assert!(load_project_config(Some(tmp.path()), true).is_err());
    }
}
