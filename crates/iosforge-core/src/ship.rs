//! TestFlight releases built, signed and uploaded on this machine (`iosforge deploy --local`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::builder::{run_check, verify_app_bundle};
use crate::config::{project_key, ProjectConfig};
use crate::deploy::{find_forbidden_files, git_out};
use crate::error::{ForgeError, Result};
use crate::paths::ForgePaths;
use crate::signing::signing_dir_for;
use crate::util::{info, ok, run_cmd, set_mode_600, warn};
use crate::watchos::{
    embedded_watch_app, project_file, require_tools, run_isolated, verify_embedded_watch_app,
    x86sim,
};

const RISK: &str = "Apple's agreement allows its SDKs only on Apple-branded computers. An app signed or uploaded from Linux is built outside those terms, which could put your Apple Developer Program membership at risk. `iosforge deploy --main` releases from GitHub's Macs instead.";

#[derive(Serialize, Deserialize)]
struct ApiKey {
    key_id: String,
    issuer_id: String,
}

fn api_key_files(cfg: &ProjectConfig, paths: &ForgePaths) -> (PathBuf, PathBuf) {
    let dir = signing_dir_for(cfg, paths);
    (dir.join("asc.json"), dir.join("asc-key.p8"))
}

/// Keep an App Store Connect API key on this machine, readable by this user only.
pub fn store_local_api_key(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    key_id: &str,
    issuer_id: &str,
    p8: &Path,
) -> Result<()> {
    let text = std::fs::read_to_string(p8)
        .map_err(|e| ForgeError::new(format!("Cannot read {}: {e}", p8.display())))?;
    if !text.contains("PRIVATE KEY") {
        return Err(ForgeError::new(format!(
            "{} is not a private key (.p8).",
            p8.display()
        )));
    }
    let (ids, key) = api_key_files(cfg, paths);
    std::fs::create_dir_all(signing_dir_for(cfg, paths))?;
    // Made private before the secret goes in.
    std::fs::write(&key, "")?;
    set_mode_600(&key)?;
    std::fs::write(&key, text)?;
    let api = ApiKey {
        key_id: key_id.trim().into(),
        issuer_id: issuer_id.trim().into(),
    };
    std::fs::write(&ids, serde_json::to_string(&api).unwrap_or_default())?;
    ok(&format!("App Store Connect key kept in {}", key.display()));
    Ok(())
}

fn api_key_env(cfg: &ProjectConfig, paths: &ForgePaths) -> Result<Vec<(&'static str, String)>> {
    let (ids, key) = api_key_files(cfg, paths);
    let api: Option<ApiKey> = std::fs::read_to_string(ids)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    match api {
        Some(api) if key.is_file() => Ok(vec![
            ("ASC_KEY_ID", api.key_id),
            ("ASC_ISSUER_ID", api.issuer_id),
            ("ASC_KEY_PATH", key.to_string_lossy().to_string()),
        ]),
        _ => Err(ForgeError::new(
            "No App Store Connect key on this machine. Run `iosforge signing asc --local --key-id <id> --issuer-id <id> --p8 <AuthKey.p8>`. Keys saved as GitHub secrets cannot be read back.",
        )),
    }
}

/// Where a compiled asset catalog's metadata block names its platform, padded with zeros.
const CAR_PLATFORM: std::ops::Range<usize> = 516..772;

/// The Linux icon compiler names "ios" as the platform of every catalog. Apple's own Watch
/// catalogs say "watch", and App Store Connect refuses a Watch app whose catalog does not (90562).
fn label_watch_catalog(car: &mut [u8]) -> Result<()> {
    let block = car.windows(CAR_PLATFORM.end).position(|w| {
        w.starts_with(b"META\0") && matches!(&w[516..522], b"ios\0\0\0" | b"watch\0")
    });
    let start = block
        .ok_or_else(|| ForgeError::new("An asset catalog in the Watch app names no platform."))?;
    let field = &mut car[start + CAR_PLATFORM.start..start + CAR_PLATFORM.end];
    field.fill(0);
    field[..5].copy_from_slice(b"watch");
    Ok(())
}

/// Must run before signing, which seals every file.
fn label_watch_catalogs(dir: &Path) -> Result<()> {
    for entry in std::fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            label_watch_catalogs(&path)?;
        } else if path.extension().is_some_and(|e| e == "car") {
            let mut car = std::fs::read(&path)?;
            label_watch_catalog(&mut car)?;
            std::fs::write(&path, car)?;
        }
    }
    Ok(())
}

/// Apps, extensions, frameworks and libraries in `bundle`, innermost first, itself last.
fn code_inside(bundle: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            if is_dir {
                walk(&path, found);
            }
            let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if (is_dir && matches!(kind, "app" | "appex" | "framework"))
                || (!is_dir && kind == "dylib")
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(bundle, &mut found);
    found.push(bundle.to_path_buf());
    found
}

/// Where x86Sim wrote the entitlements of `code`, a part of `owner`. Libraries have none.
fn entitlements_for(code: &Path, owner: &Path, identity: &Path) -> Option<PathBuf> {
    if code == owner {
        return Some(identity.join("entitlements.plist"));
    }
    if code.extension()? != "appex" {
        return None;
    }
    let name = code.file_stem()?.to_string_lossy();
    Some(identity.join(format!("{name}-entitlements.plist")))
}

fn team_of(identity: &Path) -> Result<String> {
    let file = identity.join("entitlements.plist");
    plist::Value::from_file(&file)
        .ok()
        .and_then(|v| {
            let team = v
                .as_dictionary()?
                .get("com.apple.developer.team-identifier")?;
            Some(team.as_string()?.to_string())
        })
        .ok_or_else(|| ForgeError::new(format!("No team in {}", file.display())))
}

fn sign(paths: &ForgePaths, app: &Path, watch: Option<&Path>, work: &Path) -> Result<()> {
    let rcodesign = paths.watchos_home().join(".local/bin/rcodesign");
    let rcodesign = rcodesign.to_string_lossy().to_string();
    let ids = [work.join("identity"), work.join("identity-watch")];
    for code in code_inside(app) {
        let (owner, identity) = match watch {
            Some(watch) if code.starts_with(watch) => (watch, &ids[1]),
            _ => (app, &ids[0]),
        };
        let team = team_of(identity)?;
        let text = |p: PathBuf| p.to_string_lossy().to_string();
        let (key, cert) = (
            text(identity.join("key.pem")),
            text(identity.join("cert.der")),
        );
        let entitlements = entitlements_for(&code, owner, identity).map(text);
        let code = text(code);
        let mut args = vec![
            rcodesign.as_str(),
            "sign",
            "--shallow",
            "--pem-file",
            &key,
            "--certificate-der-file",
            &cert,
            "--team-name",
            &team,
        ];
        if let Some(entitlements) = &entitlements {
            args.extend(["--entitlements-xml-file", entitlements]);
        }
        args.push(&code);
        run_isolated(paths, &[], None, &args)?;
    }
    Ok(())
}

/// One more than the highest number used here or by the GitHub workflow, which counts its runs.
fn next_build_number(cfg: &ProjectConfig, paths: &ForgePaths, used: &Path) -> u64 {
    let number = |text: String| text.trim().parse::<u64>().unwrap_or(0);
    let here = std::fs::read_to_string(used).map(number).unwrap_or(0);
    let workflow = [
        "run",
        "list",
        "--workflow",
        &cfg.deploy.workflow,
        "--limit",
        "1",
        "--json",
        "number",
        "--jq",
        ".[0].number // 0",
    ];
    let env = paths.build_env();
    let github = run_cmd(
        "gh",
        &workflow,
        Some(&cfg.root),
        Some(&env),
        true,
        false,
        None,
    )
    .map(|out| number(out.stdout))
    .unwrap_or(0);
    here.max(github) + 1
}

pub struct ShipOptions {
    /// Sign with a test identity, check everything, and send nothing to Apple.
    pub dry_run: bool,
    pub accept_risk: bool,
    pub build_number: Option<u64>,
}

pub fn ship_local(cfg: &ProjectConfig, paths: &ForgePaths, opts: &ShipOptions) -> Result<()> {
    if !opts.accept_risk {
        return Err(ForgeError::with_code(
            format!("{RISK}\nTo go on anyway, add --accept-risk."),
            2,
        ));
    }
    require_tools(paths)?;
    if !git_out(&cfg.root, &["status", "--porcelain"])?
        .trim()
        .is_empty()
    {
        return Err(ForgeError::with_code(
            "Commit your changes first, so the release matches a commit.",
            2,
        ));
    }
    let head = git_out(&cfg.root, &["rev-parse", "--short=12", "HEAD"])?;
    let forbidden = find_forbidden_files(&cfg.root, "HEAD")?;
    if !forbidden.is_empty() {
        warn(&format!(
            "Secret files are committed: {}",
            forbidden.join(", ")
        ));
    }
    let credentials = if opts.dry_run {
        Vec::new()
    } else {
        api_key_env(cfg, paths)?
    };

    let state = paths.state.join("ship").join(project_key(cfg));
    let work = state.join("work");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(work.join("Payload"))?;
    let used = state.join("last-build-number");
    let number = opts
        .build_number
        .unwrap_or_else(|| next_build_number(cfg, paths, &used))
        .to_string();
    let text = |p: &Path| p.to_string_lossy().to_string();

    run_check(cfg, paths)?;
    info(&format!(
        "Building release {number} from {}...",
        head.trim()
    ));
    if !cfg.build.project_spec.is_empty() && cfg.root.join(&cfg.build.project_spec).is_file() {
        let generate = ["xcodegen", "generate", "--spec", &cfg.build.project_spec];
        run_isolated(paths, &[], Some(&cfg.root), &generate)?;
    }
    let sim = x86sim(paths)?;
    let archive = work.join("App.xcarchive");
    let (archive_s, derived, project) = (
        text(&archive),
        text(&work.join("DerivedData")),
        project_file(cfg),
    );
    let version = format!("CURRENT_PROJECT_VERSION={number}");
    let command = [
        sim.as_str(),
        "tool",
        "xcodebuild",
        "archive",
        "-quiet",
        "-project",
        &project,
        "-scheme",
        cfg.effective_scheme(),
        "-configuration",
        "Release",
        "-destination",
        "generic/platform=iOS",
        "-archivePath",
        &archive_s,
        "-derivedDataPath",
        &derived,
        "CODE_SIGNING_ALLOWED=NO",
        &version,
    ];
    run_isolated(paths, &[], Some(&cfg.root), &command)?;

    let name = format!("{}.app", cfg.effective_app_name());
    let app = work.join("Payload").join(&name);
    std::fs::rename(archive.join("Products/Applications").join(&name), &app)?;
    let accept = ("X86SIM_SHIP_ACCEPT_RISK", "1".to_string());
    let ship = |args: &[&str], extra: &[(&'static str, String)]| {
        let mut command = vec![sim.as_str(), "dev", "ship"];
        command.extend(args);
        let env = [&[accept.clone()], extra].concat();
        run_isolated(paths, &env, None, &command)
    };
    let app_s = text(&app);
    ship(&["stamp", &app_s, &number], &[])?;
    let plist = verify_app_bundle(
        &app,
        "device",
        &cfg.build.expected_plugins,
        &cfg.build.required_plist_keys,
    )?;
    let built = plist.get("CFBundleVersion").and_then(|v| v.as_string());
    if built != Some(number.as_str()) {
        return Err(ForgeError::new(format!(
            "The app has build number {built:?}, not {number}. Its Info.plist must use $(CURRENT_PROJECT_VERSION)."
        )));
    }

    info("Signing...");
    let kind = if opts.dry_run {
        "test-identity"
    } else {
        "identity"
    };
    ship(&[kind, &app_s, &text(&work.join("identity"))], &credentials)?;
    let watch = embedded_watch_app(cfg, &app);
    let watch = cfg.has_watch_app().then_some(watch.as_path());
    if let Some(watch) = watch {
        verify_embedded_watch_app(cfg, &app, &plist, "device")?;
        label_watch_catalogs(watch)?;
        // x86Sim makes profiles for an app and its extensions, but not for a Watch app inside.
        let out = text(&work.join("identity-watch"));
        ship(&[kind, &text(watch), &out], &credentials)?;
    }
    let team = team_of(&work.join("identity"))?;
    if !opts.dry_run && !cfg.deploy.team_id.is_empty() && team != cfg.deploy.team_id {
        return Err(ForgeError::new(format!(
            "The App Store Connect key belongs to team {team}, but iosforge.toml says {}.",
            cfg.deploy.team_id
        )));
    }
    sign(paths, &app, watch, &work)?;

    let ipa = text(&work.join("App.ipa"));
    let zip = ["zip", "-qry", &ipa, "Payload"];
    run_isolated(paths, &[], Some(&work), &zip)?;
    info("Checking the signed app...");
    ship(&["validate", &ipa], &[])?;
    if opts.dry_run {
        ok(&format!(
            "Dry run passed: build {number} is signed with a test identity in {ipa}. Nothing was sent to Apple."
        ));
        return Ok(());
    }

    // Apple refuses a number it has seen, even from an upload that failed later.
    std::fs::write(&used, &number)?;
    info(&format!("Uploading build {number} to App Store Connect..."));
    ship(&["upload", &ipa], &credentials)?;
    ok(&format!(
        "Uploaded build {number} ({}). TestFlight shows it when Apple has processed it.",
        head.trim()
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(tmp: &Path) -> (ProjectConfig, ForgePaths) {
        let root = tmp.join("app");
        std::fs::create_dir_all(&root).unwrap();
        let paths = ForgePaths {
            home: tmp.join("h"),
            state: tmp.join("s"),
            signing_dir: tmp.join("k"),
        };
        (crate::config::detect_project_config(&root), paths)
    }

    #[test]
    fn signs_inner_code_first_with_its_own_entitlements() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Sky.app");
        let watch = app.join("Watch/SkyWatch.app");
        for dir in [
            app.join("PlugIns/W.appex"),
            app.join("Frameworks/F.framework"),
            watch.join("PlugIns/C.appex"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let order = code_inside(&app);
        let at = |p: &Path| order.iter().position(|o| o == p).unwrap();
        assert_eq!(order.len(), 5);
        assert!(at(&watch.join("PlugIns/C.appex")) < at(&watch));
        assert_eq!(at(&app), 4);

        let id = Path::new("/id");
        let of = |code: &Path, owner: &Path| entitlements_for(code, owner, id);
        assert_eq!(of(&watch, &watch), Some(id.join("entitlements.plist")));
        assert_eq!(
            of(&app.join("PlugIns/W.appex"), &app),
            Some(id.join("W-entitlements.plist"))
        );
        assert_eq!(of(&app.join("Frameworks/F.framework"), &app), None);
    }

    #[test]
    fn watch_catalogs_name_the_watch() {
        let mut car = b"BOMStore METADATA".to_vec();
        let start = car.len();
        car.extend([0; 1028]);
        car[start..start + 4].copy_from_slice(b"META");
        car[start + 516..start + 519].copy_from_slice(b"ios");
        let before = car.len();
        label_watch_catalog(&mut car).unwrap();
        assert_eq!(&car[start + 516..start + 523], b"watch\0\0");
        assert_eq!(car.len(), before);
        label_watch_catalog(&mut car).unwrap();
        assert!(label_watch_catalog(&mut [0; 2000]).is_err());
    }

    #[test]
    fn asks_to_accept_the_risk_before_anything_else() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, paths) = project(tmp.path());
        let opts = ShipOptions {
            dry_run: false,
            accept_risk: false,
            build_number: None,
        };
        let err = ship_local(&cfg, &paths, &opts).unwrap_err();
        assert!(err.to_string().contains("--accept-risk"), "{err}");
    }

    #[test]
    fn keeps_the_api_key_private() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, paths) = project(tmp.path());
        assert!(api_key_env(&cfg, &paths).is_err());
        let p8 = tmp.path().join("AuthKey.p8");
        std::fs::write(&p8, "not a key").unwrap();
        assert!(store_local_api_key(&cfg, &paths, "K", "I", &p8).is_err());
        std::fs::write(&p8, "-----BEGIN PRIVATE KEY-----\n").unwrap();
        store_local_api_key(&cfg, &paths, " K\n", "I", &p8).unwrap();
        let env = api_key_env(&cfg, &paths).unwrap();
        assert_eq!(env[0], ("ASC_KEY_ID", "K".to_string()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&env[2].1).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
