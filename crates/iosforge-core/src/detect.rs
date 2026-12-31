//! Works out an `iosforge.toml` from an existing XcodeGen project (`iosforge adopt`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_norway::{Mapping, Value};

use crate::config::{
    slugify, BuildConfig, CheckConfig, DeployConfig, ProjectConfig, SimulatorConfig, WatchConfig,
    WatchosConfig,
};

/// Frameworks that do not exist on Linux. A package importing one cannot run `swift test` here.
const APPLE_FRAMEWORKS: &[&str] = &[
    "ActivityKit",
    "AlarmKit",
    "AppIntents",
    "AppKit",
    "ARKit",
    "AudioToolbox",
    "AuthenticationServices",
    "AVFoundation",
    "AVKit",
    "BackgroundTasks",
    "CloudKit",
    "Combine",
    "Contacts",
    "CoreAudio",
    "CoreBluetooth",
    "CoreData",
    "CoreGraphics",
    "CoreHaptics",
    "CoreImage",
    "CoreLocation",
    "CoreML",
    "CoreMedia",
    "CoreMotion",
    "CoreText",
    "CryptoKit",
    "EventKit",
    "GameKit",
    "HealthKit",
    "HomeKit",
    "ImageIO",
    "LocalAuthentication",
    "MapKit",
    "MediaPlayer",
    "MessageUI",
    "Metal",
    "MetalKit",
    "MultipeerConnectivity",
    "MusicKit",
    "NaturalLanguage",
    "Network",
    "NetworkExtension",
    "OSLog",
    "PassKit",
    "PDFKit",
    "Photos",
    "PhotosUI",
    "QuartzCore",
    "QuickLook",
    "RealityKit",
    "SafariServices",
    "SceneKit",
    "Security",
    "Speech",
    "SpriteKit",
    "StoreKit",
    "SwiftData",
    "SwiftUI",
    "TipKit",
    "UIKit",
    "UniformTypeIdentifiers",
    "UserNotifications",
    "Vision",
    "WatchConnectivity",
    "WatchKit",
    "WeatherKit",
    "WebKit",
    "WidgetKit",
    "os",
];

type Vars = HashMap<String, String>;

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Paths in XcodeGen are a string, a `path:` mapping, or a list of either.
fn paths_in(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Sequence(items)) => items.iter().flat_map(|v| paths_in(Some(v))).collect(),
        Some(map @ Value::Mapping(_)) => paths_in(map.get("path")),
        _ => Vec::new(),
    }
}

fn read_xcconfig(path: &Path, vars: &mut Vars, depth: u8) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let include = Regex::new(r#"^#include\??\s*"([^"]+)""#).unwrap();
    let setting = Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$").unwrap();
    for raw in text.lines() {
        let line = raw.split("//").next().unwrap_or("").trim();
        if let Some(cap) = include.captures(raw.trim()) {
            if depth < 8 {
                let dir = path.parent().unwrap_or(Path::new("."));
                read_xcconfig(&dir.join(&cap[1]), vars, depth + 1);
            }
        } else if let Some(cap) = setting.captures(line) {
            vars.insert(
                cap[1].to_string(),
                cap[2].trim().trim_end_matches(';').to_string(),
            );
        }
    }
}

/// Add the build settings of a project or target, xcconfig files first, as Xcode does.
fn add_settings(root: &Path, owner: &Value, vars: &mut Vars) {
    if let Some(Value::Mapping(files)) = owner.get("configFiles") {
        let mut files: Vec<(String, String)> = files
            .iter()
            .filter_map(|(k, v)| Some((scalar(k)?.to_lowercase(), scalar(v)?)))
            .collect();
        files.sort_by_key(|(name, _)| name == "release");
        for (_, file) in files {
            read_xcconfig(&root.join(file), vars, 0);
        }
    }
    let Some(settings) = owner.get("settings") else {
        return;
    };
    let mut add = |value: Option<&Value>| {
        if let Some(Value::Mapping(map)) = value {
            for (k, v) in map {
                if let (Some(k), Some(v)) = (scalar(k), scalar(v)) {
                    vars.insert(k, v);
                }
            }
        }
    };
    if let Some(Value::Mapping(configs)) = settings.get("configs") {
        for (_, config) in configs {
            add(Some(config));
        }
    }
    add(Some(settings));
    add(settings.get("base"));
}

/// Expand `$(NAME)` and `${NAME}`; `None` when a variable is unknown.
fn resolve(name: &str, vars: &Vars) -> Option<String> {
    let var = Regex::new(r"\$[({]([A-Za-z0-9_]+)(?::[^)}]*)?[)}]").unwrap();
    let mut value = vars.get(name)?.clone();
    for _ in 0..10 {
        let Some(cap) = var.captures(&value) else {
            break;
        };
        let replacement = vars.get(&cap[1])?;
        value = value.replace(&cap[0], replacement);
    }
    let value = value.trim().trim_matches('"').to_string();
    (!value.is_empty() && !value.contains('$')).then_some(value)
}

fn swift_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            swift_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "swift") {
            out.push(path);
        }
    }
}

/// The test targets of a Swift package that contain Swift files.
fn package_tests(package: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(package.join("Tests"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let mut files = Vec::new();
            swift_files(&e.path(), &mut files);
            !files.is_empty()
        })
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    found.sort();
    found
}

/// Declaring iOS as a platform says nothing about Linux; what the code imports does.
fn needs_apple_frameworks(package: &Path) -> bool {
    let manifest = std::fs::read_to_string(package.join("Package.swift")).unwrap_or_default();
    if manifest.contains(".linkedFramework(") || manifest.contains(".binaryTarget(") {
        return true;
    }
    let import = Regex::new(
        r"(?m)^\s*(?:@\w+(?:\([^)]*\))?\s+)*(?:(?:public|package|internal|private|fileprivate)\s+)?import\s+(?:(?:struct|class|enum|protocol|func|var|let|typealias)\s+)?(\w+)",
    )
    .unwrap();
    let mut files = Vec::new();
    swift_files(&package.join("Sources"), &mut files);
    swift_files(&package.join("Tests"), &mut files);
    files.iter().any(|file| {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let found = import.captures_iter(&text).any(|cap| {
            APPLE_FRAMEWORKS.contains(&&cap[1])
                && !text.contains(&format!("canImport({})", &cap[1]))
        });
        found
    })
}

fn relative(path: &str) -> String {
    path.trim_start_matches("./")
        .trim_end_matches('/')
        .to_string()
}

/// Add `path` unless it is missing, outside the project, or already covered by a parent folder.
fn add_path(root: &Path, paths: &mut Vec<String>, path: &str) {
    let path = relative(path);
    let covered = paths
        .iter()
        .any(|p| Path::new(&path).starts_with(Path::new(p)));
    if !path.is_empty() && !path.starts_with("..") && !covered && root.join(&path).exists() {
        paths.push(path);
    }
}

fn camel_case(root: &Path) -> String {
    root.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("App")
        .split(['-', '_', ' '])
        .filter_map(|part| {
            let mut chars = part.chars();
            let first = chars.next()?;
            Some(first.to_uppercase().collect::<String>() + chars.as_str())
        })
        .collect()
}

pub fn detect_project_config(root: &Path) -> ProjectConfig {
    let root = crate::util::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let spec_path = root.join("project.yml");
    let spec: Value = std::fs::read_to_string(&spec_path)
        .ok()
        .and_then(|text| serde_norway::from_str(&text).ok())
        .unwrap_or(Value::Null);

    let name = spec
        .get("name")
        .and_then(scalar)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| camel_case(&root));
    let name = if name.is_empty() { "App".into() } else { name };

    let empty = Mapping::new();
    let targets: Vec<(String, &Value)> = spec
        .get("targets")
        .and_then(|t| t.as_mapping())
        .unwrap_or(&empty)
        .iter()
        .filter_map(|(k, v)| Some((scalar(k)?, v)))
        .collect();
    let kind = |t: &Value| t.get("type").and_then(scalar).unwrap_or_default();
    let on_ios = |t: &Value| match t.get("platform") {
        Some(Value::String(p)) => p == "iOS" || p == "auto",
        Some(Value::Sequence(list)) => list.iter().any(|p| p.as_str() == Some("iOS")),
        _ => true,
    };
    let is_test = |n: &str, t: &Value| {
        kind(t) == "bundle.unit-test" || (kind(t).is_empty() && n.ends_with("Tests"))
    };

    // The app itself, not a widget or test target that happens to be listed first.
    let app = targets
        .iter()
        .find(|(n, t)| kind(t) == "application" && on_ios(t) && *n == name)
        .or_else(|| {
            targets
                .iter()
                .find(|(_, t)| kind(t) == "application" && on_ios(t))
        })
        .or_else(|| targets.iter().find(|(n, _)| *n == name));
    let app_name = app.map(|(n, _)| n.clone()).unwrap_or_else(|| name.clone());

    let mut vars = Vars::new();
    add_settings(&root, &spec, &mut vars);
    if let Some((target, value)) = app {
        vars.insert("TARGET_NAME".into(), target.clone());
        vars.insert("PRODUCT_NAME".into(), target.clone());
        add_settings(&root, value, &mut vars);
    }
    let bundle_id = resolve("PRODUCT_BUNDLE_IDENTIFIER", &vars)
        .or_else(|| {
            let prefix = spec.get("options")?.get("bundleIdPrefix")?.as_str()?;
            Some(format!("{prefix}.{app_name}"))
        })
        .unwrap_or_else(|| format!("com.example.{}", name.to_lowercase()));
    let team_id = resolve("DEVELOPMENT_TEAM", &vars).unwrap_or_default();

    let mut plugins = Vec::new();
    let mut linked_packages = Vec::new();
    if let Some(Value::Sequence(deps)) = app.and_then(|(_, t)| t.get("dependencies")) {
        for dep in deps {
            if let Some(package) = dep.get("package").and_then(scalar) {
                linked_packages.push(package);
            }
            let Some(target) = dep.get("target").and_then(scalar) else {
                continue;
            };
            if let Some((_, value)) = targets.iter().find(|(n, _)| *n == target) {
                if kind(value).starts_with("app-extension") {
                    let product = value.get("productName").and_then(scalar).unwrap_or(target);
                    plugins.push(format!("{product}.appex"));
                }
            }
        }
    }

    let mut watch_apps = targets
        .iter()
        .filter(|(_, t)| {
            kind(t) == "application"
                && t.get("platform").and_then(scalar).as_deref() == Some("watchOS")
        })
        .map(|(n, t)| {
            let product = t.get("productName").and_then(scalar);
            (n.clone(), product.unwrap_or_else(|| n.clone()))
        });
    let (watch_scheme, watch_app_name) = watch_apps.next().unwrap_or_default();

    let mut test_bundles: Vec<String> = targets
        .iter()
        .filter(|(n, t)| is_test(n, t) && on_ios(t))
        .map(|(n, _)| n.clone())
        .collect();
    if targets.is_empty() && root.join(format!("{name}Tests")).is_dir() {
        test_bundles.push(format!("{name}Tests"));
    }

    // Local packages: the ones XcodeGen lists, plus everything in Packages/.
    let mut packages: BTreeMap<String, Option<String>> = BTreeMap::new();
    for entry in std::fs::read_dir(root.join("Packages"))
        .into_iter()
        .flatten()
        .flatten()
    {
        packages.insert(
            format!("Packages/{}", entry.file_name().to_string_lossy()),
            None,
        );
    }
    if let Some(Value::Mapping(map)) = spec.get("packages") {
        for (key, value) in map {
            if let (Some(key), Some(path)) = (scalar(key), value.get("path").and_then(scalar)) {
                packages.insert(relative(&path), Some(key));
            }
        }
    }
    packages.retain(|path, _| root.join(path).join("Package.swift").is_file());

    let mut swift_packages = Vec::new();
    let mut package_test_targets = BTreeMap::new();
    for (path, key) in &packages {
        let dir = root.join(path);
        let tests = package_tests(&dir);
        if tests.is_empty() {
            continue;
        }
        if !needs_apple_frameworks(&dir) {
            swift_packages.push(path.clone());
        } else if key.as_ref().is_some_and(|k| linked_packages.contains(k)) {
            // Needs iOS, so its tests run inside the app on the simulated iPhone.
            for test in tests {
                package_test_targets.insert(test.clone(), format!("{path}/Tests/{test}"));
            }
        }
    }

    let mut watch_paths = Vec::new();
    for path in [
        name.as_str(),
        &format!("{name}Tests"),
        "Packages",
        "Configs",
        "project.yml",
    ] {
        add_path(&root, &mut watch_paths, path);
    }
    for (_, target) in &targets {
        for path in paths_in(target.get("sources")) {
            add_path(&root, &mut watch_paths, &path);
        }
    }
    for path in packages.keys() {
        add_path(&root, &mut watch_paths, path);
    }
    for owner in std::iter::once(&spec).chain(targets.iter().map(|(_, t)| *t)) {
        if let Some(Value::Mapping(files)) = owner.get("configFiles") {
            for file in files.values().filter_map(scalar) {
                add_path(&root, &mut watch_paths, &file);
            }
        }
    }

    // A scheme named after the project wins; otherwise Xcode makes one per target.
    let scheme = match spec.get("schemes") {
        Some(s) if s.get(name.as_str()).is_some() => name.clone(),
        _ => app_name.clone(),
    };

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
            scheme: scheme.clone(),
            app_name,
            expected_plugins: plugins,
            required_plist_keys: Vec::new(),
        },
        sim: SimulatorConfig {
            device_name: slugify(&name),
            rig_scheme: format!("{scheme}Rig"),
            test_bundles,
            package_test_targets,
            ..SimulatorConfig::default()
        },
        watchos: WatchosConfig {
            scheme: watch_scheme,
            app_name: watch_app_name,
            ..WatchosConfig::default()
        },
        watch: WatchConfig {
            watch_paths,
            ..WatchConfig::default()
        },
        deploy: DeployConfig {
            team_id,
            signing_cn: format!("{name} CI"),
            ..DeployConfig::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn package(root: &Path, name: &str, import: &str) {
        let dir = format!("Packages/{name}");
        write(
            root,
            &format!("{dir}/Package.swift"),
            "platforms: [.iOS(.v18)]\n",
        );
        write(root, &format!("{dir}/Sources/{name}/A.swift"), import);
        write(
            root,
            &format!("{dir}/Tests/{name}Tests/T.swift"),
            "import XCTest\n",
        );
    }

    #[test]
    fn reads_ids_from_xcconfig_and_finds_widgets_and_package_tests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            root,
            "project.yml",
            r#"
name: Sky
configFiles: { Debug: Configs/Id.xcconfig, Release: Configs/Id.xcconfig }
packages:
  SkyCore: { path: Packages/SkyCore }
  SkyUI: { path: Packages/SkyUI }
targets:
  SkyWidgets:
    type: app-extension
    platform: iOS
    sources: [SkyWidgets]
    settings: { base: { PRODUCT_BUNDLE_IDENTIFIER: $(APP_ID).widgets } }
  Sky:
    type: application
    platform: iOS
    sources: [{ path: Sky }]
    dependencies: [{ package: SkyCore }, { package: SkyUI }, { target: SkyWidgets }]
    settings: { base: { PRODUCT_BUNDLE_IDENTIFIER: $(APP_ID) } }
  SkyWatch: { type: application, platform: watchOS, sources: [SkyWatch] }
  SkyTests: { type: bundle.unit-test, platform: iOS, sources: SkyTests }
  SkyFlowTests: { type: bundle.ui-testing, platform: iOS }
"#,
        );
        write(root, "Configs/Id.xcconfig", "#include \"Base.xcconfig\"\n// note\nAPP_ID = org.$(ORG).sky // app\nDEVELOPMENT_TEAM = $(TEAM)\n");
        write(
            root,
            "Configs/Base.xcconfig",
            "ORG = real\nTEAM = ABCDE12345\n",
        );
        for dir in ["Sky", "SkyWidgets", "SkyTests", "SkyWatch"] {
            write(root, &format!("{dir}/A.swift"), "");
        }
        package(
            root,
            "SkyCore",
            "import Foundation\n#if canImport(os)\nimport os\n#endif\n",
        );
        package(root, "SkyUI", "@preconcurrency import SwiftUI\n");

        let cfg = detect_project_config(root);
        assert_eq!(cfg.bundle_id, "org.real.sky");
        assert_eq!(cfg.deploy.team_id, "ABCDE12345");
        assert_eq!(cfg.build.expected_plugins, ["SkyWidgets.appex"]);
        assert_eq!(cfg.check.swift_packages, ["Packages/SkyCore"]);
        assert_eq!(cfg.sim.test_bundles, ["SkyTests"]);
        assert_eq!(cfg.watch_app_name(), "SkyWatch");
        assert_eq!(cfg.effective_app_name(), "Sky");
        assert!(cfg.watch.watch_paths.contains(&"SkyWatch".to_string()));
        assert_eq!(
            cfg.sim.package_test_targets["SkyUITests"],
            "Packages/SkyUI/Tests/SkyUITests"
        );
        for path in ["Sky", "SkyTests", "SkyWidgets", "Configs", "Packages"] {
            assert!(cfg.watch.watch_paths.contains(&path.to_string()), "{path}");
        }
    }

    #[test]
    fn quoted_ids_prefixes_and_app_targets_with_another_name() {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "project.yml", "name: Sky\ntargets:\n  Sky iOS:\n    type: application\n    platform: iOS\n    settings:\n      PRODUCT_BUNDLE_IDENTIFIER: \"org.real.sky\"\n");
        let cfg = detect_project_config(tmp.path());
        assert_eq!(cfg.bundle_id, "org.real.sky");
        assert_eq!(cfg.effective_app_name(), "Sky iOS");
        assert_eq!(cfg.effective_scheme(), "Sky iOS");

        write(tmp.path(), "project.yml", "name: Sky\noptions: { bundleIdPrefix: org.pre }\ntargets:\n  Sky: { type: application, platform: iOS }\n");
        assert_eq!(detect_project_config(tmp.path()).bundle_id, "org.pre.Sky");
    }
}
