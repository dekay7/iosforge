//! Per-project `iosforge.toml` configuration loader, serializer, and auto-detector.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::{ForgeError, Result};
use crate::paths::{DEFAULT_DEVICE_MODEL, DEFAULT_IOS_RUNTIME};

pub const CONFIG_FILENAME: &str = "iosforge.toml";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckConfig {
    #[serde(default)]
    pub swift_packages: Vec<String>,
    #[serde(default)]
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
pub struct DeployConfig {
    #[serde(default = "default_workflow")]
    pub workflow: String,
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
    pub watch: WatchConfig,
    pub deploy: DeployConfig,
}

impl ProjectConfig {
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
    watch: WatchConfig,
    #[serde(default)]
    deploy: DeployConfig,
}

#[derive(Debug, Default, Deserialize)]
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

struct ProjectYmlHints {
    name: Option<String>,
    bundle_id: Option<String>,
    team_id: Option<String>,
    test_bundles: Vec<String>,
}

fn parse_project_yml_hints(spec_path: &Path) -> ProjectYmlHints {
    let mut hints = ProjectYmlHints {
        name: None,
        bundle_id: None,
        team_id: None,
        test_bundles: Vec::new(),
    };
    let Ok(text) = std::fs::read_to_string(spec_path) else {
        return hints;
    };

    if let Ok(re) = Regex::new(r"(?m)^name:\s*([A-Za-z0-9_.-]+)") {
        if let Some(cap) = re.captures(&text) {
            hints.name = Some(cap[1].trim().to_string());
        }
    }
    if let Ok(re) = Regex::new(r"PRODUCT_BUNDLE_IDENTIFIER:\s*([A-Za-z0-9_.-]+)") {
        if let Some(cap) = re.captures(&text) {
            let val = cap[1].trim();
            if !val.contains("$(") {
                hints.bundle_id = Some(val.to_string());
            }
        }
    }
    if let Ok(re) = Regex::new(r#"DEVELOPMENT_TEAM:\s*"?([A-Z0-9]{10})"?"#) {
        if let Some(cap) = re.captures(&text) {
            hints.team_id = Some(cap[1].trim().to_string());
        }
    }
    if let Ok(re) = Regex::new(r"(?m)^  ([A-Za-z0-9_]+Tests):\s*$") {
        for cap in re.captures_iter(&text) {
            hints.test_bundles.push(cap[1].to_string());
        }
    }
    hints
}

pub fn detect_project_config(root: &Path) -> ProjectConfig {
    let root = crate::util::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let spec_path = root.join("project.yml");
    let hints = parse_project_yml_hints(&spec_path);

    let fallback_name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("App")
        .split(['-', '_', ' '])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        })
        .collect::<String>();

    let name = hints.name.unwrap_or_else(|| {
        if fallback_name.is_empty() {
            "App".to_string()
        } else {
            fallback_name
        }
    });

    let mut swift_packages = Vec::new();
    let packages_dir = root.join("Packages");
    if let Ok(entries) = std::fs::read_dir(&packages_dir) {
        let mut children: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        children.sort();
        for child in children {
            let pkg_swift = child.join("Package.swift");
            if pkg_swift.is_file() {
                let text = std::fs::read_to_string(&pkg_swift).unwrap_or_default();
                if !text.contains("iOS(") && !text.contains("UIKit") {
                    if let Ok(rel) = child.strip_prefix(&root) {
                        let posix = rel
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().to_string())
                            .collect::<Vec<_>>()
                            .join("/");
                        swift_packages.push(posix);
                    }
                }
            }
        }
    }

    let test_bundles = if !hints.test_bundles.is_empty() {
        hints.test_bundles
    } else if root.join(format!("{name}Tests")).is_dir() {
        vec![format!("{name}Tests")]
    } else {
        Vec::new()
    };

    let watch_paths = [
        name.as_str(),
        &format!("{name}Tests"),
        "Packages",
        "Configs",
        "project.yml",
    ]
    .into_iter()
    .filter(|p| root.join(p).exists())
    .map(|p| p.to_string())
    .collect();

    let bundle_id = hints
        .bundle_id
        .unwrap_or_else(|| format!("com.example.{}", name.to_lowercase()));

    ProjectConfig {
        root,
        name: name.clone(),
        bundle_id,
        config_path: None,
        check: CheckConfig {
            swift_packages,
            commands: Vec::new(),
        },
        build: BuildConfig {
            project_spec: if spec_path.is_file() {
                "project.yml".to_string()
            } else {
                String::new()
            },
            scheme: name.clone(),
            app_name: name.clone(),
            expected_plugins: Vec::new(),
            required_plist_keys: Vec::new(),
        },
        sim: SimulatorConfig {
            device_name: slugify(&name),
            device_model: DEFAULT_DEVICE_MODEL.to_string(),
            ios_runtime: DEFAULT_IOS_RUNTIME.to_string(),
            rig_scheme: format!("{name}Rig"),
            test_bundles,
            package_test_targets: BTreeMap::new(),
            ui_test_command: String::new(),
            rig_spec_override: String::new(),
        },
        watch: WatchConfig {
            watch_paths,
            interval: "2min".to_string(),
        },
        deploy: DeployConfig {
            workflow: "deploy.yml".to_string(),
            export_options: "scripts/ExportOptions.plist".to_string(),
            main_branch: "main".to_string(),
            team_id: hints.team_id.unwrap_or_default(),
            signing_cn: format!("{name} CI"),
        },
    }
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
            lines.push(format!("{k} = {}", toml_str(v)));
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
    fn invalid_toml_returns_error() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(CONFIG_FILENAME), "[project\nbroken = ").unwrap();
        assert!(load_project_config(Some(tmp.path()), true).is_err());
    }
}
