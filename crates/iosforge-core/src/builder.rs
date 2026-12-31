//! Local checks (`iosforge check`) and iOS app builds (`iosforge build`) with bundle verification.

use std::path::{Path, PathBuf};

use crate::config::ProjectConfig;
use crate::error::{ForgeError, Result};
use crate::paths::ForgePaths;
use crate::util::{info, ok, run_cmd};
use crate::watchos;

/// Returns whether there was anything to run.
pub fn run_check(cfg: &ProjectConfig, paths: &ForgePaths) -> Result<bool> {
    let env = paths.build_env();
    let mut ran_any = false;

    for cmd_str in &cfg.check.commands {
        ran_any = true;
        info(&format!("Running check command: {cmd_str}"));
        paths.run_shell(cmd_str, &cfg.root)?;
    }

    if !cfg.check.swift_packages.is_empty() {
        let swift = paths.find_tool("swift").ok_or_else(|| {
            ForgeError::new("Swift toolchain not found. Run `iosforge setup` first.")
        })?;
        let swift_s = swift.to_string_lossy().to_string();
        for pkg in &cfg.check.swift_packages {
            ran_any = true;
            let pkg_path = cfg.root.join(pkg);
            if !pkg_path.is_dir() {
                return Err(ForgeError::new(format!(
                    "Configured Swift package not found: {}",
                    pkg_path.display()
                )));
            }
            let pkg_s = pkg_path.to_string_lossy().to_string();
            info(&format!("Testing Swift package: {pkg}"));
            run_cmd(
                &swift_s,
                &["test", "--package-path", &pkg_s],
                Some(&cfg.root),
                Some(&env),
                false,
                true,
                None,
            )?;
        }
    }

    if !ran_any {
        info("No Swift packages or check commands configured in iosforge.toml.");
    } else {
        ok("All local checks passed");
    }
    Ok(ran_any)
}

pub fn verify_app_bundle(
    app_bundle: &Path,
    target: &str,
    expected_plugins: &[String],
    required_plist_keys: &[String],
) -> Result<plist::Dictionary> {
    if !app_bundle.is_dir() {
        return Err(ForgeError::new(format!(
            "Expected built app bundle at {}, but it was not found.",
            app_bundle.display()
        )));
    }

    let info_plist = app_bundle.join("Info.plist");
    if !info_plist.is_file() {
        return Err(ForgeError::new(format!(
            "Missing Info.plist in {}",
            app_bundle.display()
        )));
    }

    let val = plist::Value::from_file(&info_plist)
        .map_err(|e| ForgeError::new(format!("Failed to parse {}: {e}", info_plist.display())))?;
    let dict = val.into_dictionary().ok_or_else(|| {
        ForgeError::new(format!(
            "{} is not a dictionary plist",
            info_plist.display()
        ))
    })?;

    let expected_platform = match target {
        "simulator" => Some("iPhoneSimulator"),
        "device" => Some("iPhoneOS"),
        "watch-simulator" => Some("WatchSimulator"),
        "watch-device" => Some("WatchOS"),
        _ => None,
    };

    if let Some(exp) = expected_platform {
        if let Some(arr) = dict
            .get("CFBundleSupportedPlatforms")
            .and_then(|v| v.as_array())
        {
            let platforms: Vec<&str> = arr.iter().filter_map(|v| v.as_string()).collect();
            if !platforms.is_empty() && !platforms.contains(&exp) {
                return Err(ForgeError::new(format!(
                    "Bundle {} targets {:?}, expected {exp}",
                    app_bundle
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("app"),
                    platforms
                )));
            }
        }
    }

    for key in required_plist_keys {
        match dict.get(key) {
            None => {
                return Err(ForgeError::new(format!(
                    "Required Info.plist key '{key}' is missing in {}",
                    info_plist.display()
                )));
            }
            Some(v) => {
                if let Some(s) = v.as_string() {
                    if s.trim().is_empty() {
                        return Err(ForgeError::new(format!(
                            "Required Info.plist key '{key}' is empty in {}",
                            info_plist.display()
                        )));
                    }
                }
            }
        }
    }

    let plugins_dir = app_bundle.join("PlugIns");
    for plugin in expected_plugins {
        if !plugins_dir.join(plugin).exists() {
            return Err(ForgeError::new(format!(
                "Expected plugin '{plugin}' missing from {}",
                plugins_dir.display()
            )));
        }
    }

    Ok(dict)
}

pub fn run_build(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    target: &str,
    scheme_override: Option<&str>,
    extra_args: &[String],
    verify: bool,
) -> Result<PathBuf> {
    let triple = match target {
        "simulator" => "arm64-apple-ios-simulator",
        "device" => "arm64-apple-ios",
        "watch-simulator" | "watch-device" if cfg.has_watch_app() => "",
        "watch-simulator" | "watch-device" => {
            return Err(ForgeError::new(
                "This project has no Watch app. Set `scheme` under [watchos] in iosforge.toml.",
            ))
        }
        _ => {
            return Err(ForgeError::new(format!(
                "Unknown build target '{target}'. Choose 'simulator', 'device', 'watch-simulator' or 'watch-device'."
            )))
        }
    };

    let env = paths.build_env();
    if !cfg.has_watch_app() && paths.find_tool("xtool").is_none() {
        return Err(ForgeError::new(
            "xtool not found. Run `iosforge setup` first.",
        ));
    }

    if !cfg.build.project_spec.is_empty() && cfg.root.join(&cfg.build.project_spec).is_file() {
        let xg = paths
            .find_tool("xcodegen")
            .ok_or_else(|| ForgeError::new("xcodegen not found. Run `iosforge setup` first."))?;
        let xg_s = xg.to_string_lossy().to_string();
        info(&format!(
            "Generating Xcode project from {}...",
            cfg.build.project_spec
        ));
        run_cmd(
            &xg_s,
            &["generate", "--spec", &cfg.build.project_spec],
            Some(&cfg.root),
            Some(&env),
            false,
            true,
            None,
        )?;
    }

    if cfg.has_watch_app() {
        let watch_only = target.starts_with("watch-");
        let scheme = scheme_override.unwrap_or(if watch_only {
            &cfg.watchos.scheme
        } else {
            cfg.effective_scheme()
        });
        info(&format!(
            "Building scheme '{scheme}' for {target} with the Watch build tools..."
        ));
        let app = watchos::xcodebuild(cfg, paths, target, scheme, extra_args)?;
        if verify && watch_only {
            verify_app_bundle(&app, target, &[], &[])?;
        } else if verify {
            let phone = verify_app_bundle(
                &app,
                target,
                &cfg.build.expected_plugins,
                &cfg.build.required_plist_keys,
            )?;
            watchos::verify_embedded_watch_app(cfg, &app, &phone, target)?;
        }
        if verify {
            ok(&format!("Verified app bundle: {}", app.display()));
        }
        return Ok(app);
    }

    let use_scheme = scheme_override.unwrap_or_else(|| cfg.effective_scheme());
    let (prog, prefix) = paths.tool_cmd("xtool");
    let mut args: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
    args.extend(["dev", "build", "--scheme", use_scheme, "--triple", triple]);
    for a in extra_args {
        args.push(a.as_str());
    }

    info(&format!(
        "Building scheme '{use_scheme}' for {target} ({triple})..."
    ));
    run_cmd(&prog, &args, Some(&cfg.root), Some(&env), false, true, None)?;

    let app_bundle = cfg
        .root
        .join("xtool")
        .join(format!("{}.app", cfg.effective_app_name()));
    if verify {
        verify_app_bundle(
            &app_bundle,
            target,
            &cfg.build.expected_plugins,
            &cfg.build.required_plist_keys,
        )?;
        ok(&format!("Verified app bundle: {}", app_bundle.display()));
    }

    Ok(app_bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_bundle(root: &Path, dict: plist::Dictionary, plugins: &[&str]) -> PathBuf {
        let app = root.join("Demo.app");
        std::fs::create_dir_all(&app).unwrap();
        plist::Value::Dictionary(dict)
            .to_file_xml(app.join("Info.plist"))
            .unwrap();
        if !plugins.is_empty() {
            let pdir = app.join("PlugIns");
            std::fs::create_dir_all(&pdir).unwrap();
            for p in plugins {
                std::fs::create_dir_all(pdir.join(p)).unwrap();
            }
        }
        app
    }

    #[test]
    fn verify_valid_simulator_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let mut dict = plist::Dictionary::new();
        dict.insert(
            "CFBundleIdentifier".into(),
            plist::Value::String("org.example.demo".into()),
        );
        dict.insert(
            "CFBundleSupportedPlatforms".into(),
            plist::Value::Array(vec![plist::Value::String("iPhoneSimulator".into())]),
        );
        dict.insert(
            "NSCameraUsageDescription".into(),
            plist::Value::String("Scan".into()),
        );
        let app = make_bundle(tmp.path(), dict, &["DemoWidgets.appex"]);
        let out = verify_app_bundle(
            &app,
            "simulator",
            &["DemoWidgets.appex".into()],
            &[
                "CFBundleIdentifier".into(),
                "NSCameraUsageDescription".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            out.get("CFBundleIdentifier").and_then(|v| v.as_string()),
            Some("org.example.demo")
        );
    }

    #[test]
    fn verify_rejects_wrong_platform_and_missing_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let mut dict = plist::Dictionary::new();
        dict.insert(
            "CFBundleSupportedPlatforms".into(),
            plist::Value::Array(vec![plist::Value::String("iPhoneOS".into())]),
        );
        let app = make_bundle(tmp.path(), dict, &[]);
        assert!(verify_app_bundle(&app, "simulator", &[], &[]).is_err());
        assert!(verify_app_bundle(&app, "device", &["Missing.appex".into()], &[]).is_err());
    }
}
