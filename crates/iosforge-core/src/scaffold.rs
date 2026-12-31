//! Scaffold a new iOS project (`iosforge init`) or adopt an existing one (`iosforge adopt`).

use std::collections::BTreeMap;
use std::path::Path;

use crate::config::{
    detect_project_config, render_config_toml, slugify, BuildConfig, CheckConfig, DeployConfig,
    ProjectConfig, SimulatorConfig, WatchConfig, CONFIG_FILENAME,
};
use crate::error::{ForgeError, Result};
use crate::paths::{DEFAULT_DEVICE_MODEL, DEFAULT_IOS_RUNTIME};
use crate::templates::{
    render_app_icon_contents, render_app_swift, render_app_test, render_ci_linux_workflow,
    render_ci_macos_workflow, render_content_view, render_core_package_swift, render_core_source,
    render_core_test, render_deploy_workflow, render_export_options_plist,
    render_project_gitignore, render_project_yml, APP_ICON_PNG,
};
use crate::util::{info, ok, warn};

fn sanitize_swift_name(raw: &str) -> Result<String> {
    let cleaned: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if cleaned.is_empty() || !cleaned.chars().next().unwrap().is_ascii_alphabetic() {
        return Err(ForgeError::new(format!(
            "Invalid app name '{raw}': must start with a letter and contain letters/digits."
        )));
    }
    Ok(cleaned)
}

fn write_if_missing(path: &Path, content: impl AsRef<[u8]>, force: bool) -> Result<bool> {
    if path.exists() && !force {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(true)
}

pub fn init_project(
    target_dir: &Path,
    name: Option<&str>,
    bundle_id: Option<&str>,
    team_id: &str,
    force: bool,
) -> Result<ProjectConfig> {
    std::fs::create_dir_all(target_dir)?;
    let root = crate::util::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    let dir_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("MyApp");
    let app_name = sanitize_swift_name(name.unwrap_or(dir_name))?;
    let bid = bundle_id
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("com.example.{}", app_name.to_lowercase()));

    let cfg = ProjectConfig {
        root: root.clone(),
        name: app_name.clone(),
        bundle_id: bid.clone(),
        config_path: Some(root.join(CONFIG_FILENAME)),
        check: CheckConfig {
            swift_packages: vec![format!("Packages/{app_name}Core")],
            commands: Vec::new(),
        },
        build: BuildConfig {
            project_spec: "project.yml".to_string(),
            scheme: app_name.clone(),
            app_name: app_name.clone(),
            expected_plugins: Vec::new(),
            required_plist_keys: vec![
                "CFBundleIdentifier".to_string(),
                "CFBundleExecutable".to_string(),
            ],
        },
        watchos: Default::default(),
        sim: SimulatorConfig {
            device_name: slugify(&app_name),
            device_model: DEFAULT_DEVICE_MODEL.to_string(),
            ios_runtime: DEFAULT_IOS_RUNTIME.to_string(),
            rig_scheme: format!("{app_name}Rig"),
            test_bundles: vec![format!("{app_name}Tests")],
            package_test_targets: BTreeMap::new(),
            ui_test_command: String::new(),
            rig_spec_override: String::new(),
        },
        watch: WatchConfig {
            watch_paths: vec![
                app_name.clone(),
                format!("{app_name}Tests"),
                "Packages".to_string(),
                "project.yml".to_string(),
            ],
            interval: "2min".to_string(),
        },
        deploy: DeployConfig {
            team_id: team_id.to_string(),
            signing_cn: format!("{app_name} CI"),
            ..DeployConfig::default()
        },
    };

    let files = [
        (root.join(CONFIG_FILENAME), render_config_toml(&cfg)),
        (
            root.join(".gitignore"),
            render_project_gitignore().to_string(),
        ),
        (
            root.join("project.yml"),
            render_project_yml(&app_name, &bid, team_id),
        ),
        (
            root.join(format!("Packages/{app_name}Core/Package.swift")),
            render_core_package_swift(&app_name),
        ),
        (
            root.join(format!(
                "Packages/{app_name}Core/Sources/{app_name}Core/Greeting.swift"
            )),
            render_core_source(&app_name),
        ),
        (
            root.join(format!(
                "Packages/{app_name}Core/Tests/{app_name}CoreTests/GreetingTests.swift"
            )),
            render_core_test(&app_name),
        ),
        (
            root.join(format!("{app_name}/{app_name}App.swift")),
            render_app_swift(&app_name),
        ),
        (
            root.join(format!("{app_name}/ContentView.swift")),
            render_content_view(&app_name),
        ),
        (
            root.join(format!(
                "{app_name}/Assets.xcassets/AppIcon.appiconset/Contents.json"
            )),
            render_app_icon_contents().to_string(),
        ),
        (
            root.join(format!("{app_name}Tests/{app_name}Tests.swift")),
            render_app_test(&app_name),
        ),
        (
            root.join("scripts/ExportOptions.plist"),
            render_export_options_plist(team_id),
        ),
        (
            root.join(".github/workflows/ci-linux.yml"),
            render_ci_linux_workflow(&cfg.check.swift_packages),
        ),
        (
            root.join(".github/workflows/ci-macos.yml"),
            render_ci_macos_workflow(&app_name, &app_name),
        ),
        (
            root.join(".github/workflows/deploy.yml"),
            render_deploy_workflow(
                &app_name,
                &app_name,
                &app_name,
                &cfg.check.swift_packages,
                &cfg.deploy.export_options,
                cfg.watch_app_name(),
            ),
        ),
    ];

    // Apple refuses uploads without an icon, so start with a placeholder.
    let icon = root.join(format!(
        "{app_name}/Assets.xcassets/AppIcon.appiconset/AppIcon.png"
    ));
    let mut created = usize::from(write_if_missing(&icon, APP_ICON_PNG, force)?);
    for (path, content) in files {
        if write_if_missing(&path, &content, force)? {
            created += 1;
        }
    }

    info(&format!(
        "Initialized iOS project '{app_name}' at {} ({created} files written)",
        root.display()
    ));
    Ok(cfg)
}

pub fn adopt_project(
    target_dir: &Path,
    with_workflows: bool,
    team_id: &str,
    force: bool,
) -> Result<ProjectConfig> {
    if !target_dir.is_dir() {
        return Err(ForgeError::new(format!(
            "Directory does not exist: {}",
            target_dir.display()
        )));
    }
    let root = crate::util::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    let mut cfg = detect_project_config(&root);
    if !team_id.is_empty() {
        cfg.deploy.team_id = team_id.to_string();
    }

    let cfg_path = root.join(CONFIG_FILENAME);
    if !write_if_missing(&cfg_path, &render_config_toml(&cfg), force)? {
        warn(&format!(
            "{} already exists (use --force to overwrite).",
            cfg_path.display()
        ));
    } else {
        ok(&format!("Wrote {}", cfg_path.display()));
    }

    if with_workflows {
        let mut wf_files = vec![
            (
                root.join("scripts/ExportOptions.plist"),
                render_export_options_plist(&cfg.deploy.team_id),
            ),
            (
                root.join(".github/workflows/ci-macos.yml"),
                render_ci_macos_workflow(&cfg.name, cfg.effective_scheme()),
            ),
            (
                root.join(".github/workflows/deploy.yml"),
                render_deploy_workflow(
                    &cfg.name,
                    cfg.effective_scheme(),
                    cfg.effective_app_name(),
                    &cfg.check.swift_packages,
                    &cfg.deploy.export_options,
                    cfg.watch_app_name(),
                ),
            ),
        ];
        if !cfg.check.swift_packages.is_empty() {
            wf_files.push((
                root.join(".github/workflows/ci-linux.yml"),
                render_ci_linux_workflow(&cfg.check.swift_packages),
            ));
        }
        for (path, content) in wf_files {
            if write_if_missing(&path, &content, force)? {
                ok(&format!("Wrote {}", path.display()));
            }
        }
    }

    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_project_config;

    #[test]
    fn init_creates_valid_structure_and_plist() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("PulseApp");
        let cfg = init_project(
            &target,
            Some("PulseApp"),
            Some("org.example.pulse"),
            "TEAM123456",
            false,
        )
        .unwrap();
        assert_eq!(cfg.name, "PulseApp");
        assert!(target.join(CONFIG_FILENAME).is_file());
        assert!(target.join("project.yml").is_file());
        assert!(target
            .join("Packages/PulseAppCore/Sources/PulseAppCore/Greeting.swift")
            .is_file());
        assert!(target.join(".github/workflows/deploy.yml").is_file());

        let val = plist::Value::from_file(target.join("scripts/ExportOptions.plist")).unwrap();
        let dict = val.as_dictionary().unwrap();
        assert_eq!(
            dict.get("teamID").and_then(|v| v.as_string()),
            Some("TEAM123456")
        );

        let loaded = load_project_config(Some(&target), true).unwrap();
        assert_eq!(loaded.bundle_id, "org.example.pulse");
    }

    #[test]
    fn init_rejects_invalid_app_name() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(init_project(&tmp.path().join("123bad"), Some("123bad"), None, "", false).is_err());
    }

    #[test]
    fn adopt_preserves_existing_workflows() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("project.yml"), "name: ExistingApp\n").unwrap();
        let wf = tmp.path().join(".github/workflows");
        std::fs::create_dir_all(&wf).unwrap();
        std::fs::write(wf.join("deploy.yml"), "# custom\n").unwrap();

        adopt_project(tmp.path(), true, "", false).unwrap();
        assert!(tmp.path().join(CONFIG_FILENAME).is_file());
        assert_eq!(
            std::fs::read_to_string(wf.join("deploy.yml")).unwrap(),
            "# custom\n"
        );
    }

    #[test]
    fn workflows_only_test_packages_that_exist() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("project.yml"), "name: Plain\n").unwrap();
        adopt_project(tmp.path(), true, "", false).unwrap();
        let wf = tmp.path().join(".github/workflows");
        assert!(!wf.join("ci-linux.yml").exists());
        let deploy = std::fs::read_to_string(wf.join("deploy.yml")).unwrap();
        assert!(!deploy.contains("swift test") && !deploy.contains("needs:"));

        assert!(!deploy.contains("/Watch/"));

        let with_watch = tmp.path().join("Sky");
        std::fs::create_dir_all(&with_watch).unwrap();
        std::fs::write(
            with_watch.join("project.yml"),
            "name: Sky\ntargets:\n  Sky: { type: application, platform: iOS }\n  SkyWatch: { type: application, platform: watchOS }\n",
        )
        .unwrap();
        adopt_project(&with_watch, true, "", false).unwrap();
        let deploy =
            std::fs::read_to_string(with_watch.join(".github/workflows/deploy.yml")).unwrap();
        assert!(deploy.contains("Sky.app/Watch/SkyWatch.app/Info.plist"));

        let with_core = tmp.path().join("WithCore");
        init_project(&with_core, None, None, "", false).unwrap();
        for root in [tmp.path(), &with_watch, &with_core] {
            let text = std::fs::read_to_string(root.join(".github/workflows/deploy.yml")).unwrap();
            let yaml: serde_norway::Value = serde_norway::from_str(&text).unwrap();
            assert!(yaml["jobs"]["testflight"]["steps"].is_sequence());
            assert_eq!(yaml["jobs"].get("core").is_some(), root == with_core);
        }
    }
}
