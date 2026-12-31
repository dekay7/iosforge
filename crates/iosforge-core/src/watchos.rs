//! Apple Watch apps: build tools, builds, and tests on a paired simulated iPhone and Watch.
//!
//! The released xtool has no watchOS SDK, so projects with a Watch app build with x86Sim's own
//! app tools. Those live in a home folder of their own (`ForgePaths::watchos_home`).

use std::path::{Path, PathBuf};

use crate::builder::{run_build, verify_app_bundle};
use crate::config::{project_key, ProjectConfig};
use crate::error::{ForgeError, Result};
use crate::paths::ForgePaths;
use crate::simulator::{boot_device, is_running, lock_device, sim_cmd, sim_out};
use crate::util::{info, ok, run_cmd, warn, CmdOutput};

/// Would point Apple builds at Linux headers and libraries.
const UNSET: &[&str] = &[
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "LIBRARY_PATH",
    "LD_LIBRARY_PATH",
    "PKG_CONFIG_PATH",
    "SDKROOT",
];

/// Compiles icons and colors. x86Sim keeps the program in a cache folder.
const ACTOOL: &str = ".cache/omarchy-apple-dev/actool-build/release/actool";

/// Between tries to open an app, and before checking that it stayed open.
const PAUSE: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 0 } else { 5 });

/// What x86Sim's own xtool is compiled against: pkg-config name and Debian package.
const DEV_LIBRARIES: &[(&str, &str)] = &[
    ("libimobiledevice-1.0", "libimobiledevice-dev"),
    ("openssl", "libssl-dev"),
    ("liblzma", "liblzma-dev"),
    ("libcurl", "libcurl4-openssl-dev"),
    ("libxml-2.0", "libxml2-dev"),
];

fn sdk_bundle(paths: &ForgePaths) -> PathBuf {
    paths
        .watchos_home()
        .join(".swiftpm/swift-sdks/darwin.artifactbundle")
}

fn sdk_installed(paths: &ForgePaths) -> bool {
    let sdk = sdk_bundle(paths);
    let platforms = sdk.join("Developer/Platforms");
    // The last file of an installation.
    sdk.join("toolset-swb.json").is_file()
        && platforms.join("WatchOS.platform").is_dir()
        && platforms.join("WatchSimulator.platform").is_dir()
}

pub fn tools_installed(paths: &ForgePaths) -> bool {
    let home = paths.watchos_home();
    sdk_installed(paths)
        && home
            .join(".local/share/omarchy-apple-dev/swiftbuild")
            .is_dir()
        && home.join(ACTOOL).is_file()
}

pub(crate) fn require_tools(paths: &ForgePaths) -> Result<()> {
    if tools_installed(paths) {
        return Ok(());
    }
    Err(ForgeError::new(
        "This needs the Watch build tools, which also make local releases. Run `iosforge setup --watchos --xcode <Xcode.xip>`.",
    ))
}

/// Run a command in the Watch tools' own home folder, with `extra` variables on top.
pub(crate) fn run_isolated(
    paths: &ForgePaths,
    extra: &[(&str, String)],
    cwd: Option<&Path>,
    command: &[&str],
) -> Result<CmdOutput> {
    let home = paths.watchos_home();
    let mut env = paths.build_env();
    let mut dirs = vec![home.join(".local/share/x86sim-dev/shims/apple-tool-lines")];
    dirs.extend(paths.tool_dirs());
    dirs.push(paths.watchos_sysroot().join("usr/bin"));
    // Another xtool on PATH would be used instead of x86Sim's, and has no Watch support.
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    dirs.extend(std::env::split_paths(&inherited).filter(|d| !d.join("xtool").exists()));
    if let Ok(path) = std::env::join_paths(dirs) {
        env.insert("PATH".into(), path.to_string_lossy().to_string());
    }
    let home_s = home.to_string_lossy().to_string();
    env.insert("HOME".into(), home_s.clone());
    // Swift programs look up the real home folder unless this is set.
    env.insert("CFFIXED_USER_HOME".into(), home_s);
    for (key, value) in extra {
        env.insert(key.to_string(), value.clone());
    }

    let mut args: Vec<&str> = Vec::new();
    for name in UNSET {
        if !extra.iter().any(|(key, _)| key == name) {
            env.remove(*name);
            args.extend(["-u", name]);
        }
    }
    args.extend(command);
    run_cmd("env", &args, cwd, Some(&env), false, true, None)
}

pub(crate) fn x86sim(paths: &ForgePaths) -> Result<String> {
    paths
        .find_tool("x86sim")
        .map(|p| p.to_string_lossy().to_string())
        .ok_or_else(|| ForgeError::new("x86sim not found. Run `iosforge sim setup` first."))
}

/// Unpack the development libraries next to the tools when the system has none, so setup needs
/// no root. Returns the variables that make compilers find them.
fn dev_library_env(paths: &ForgePaths) -> Result<Vec<(&'static str, String)>> {
    let has = |name: &str| {
        run_cmd(
            "pkg-config",
            &["--exists", name],
            None,
            None,
            true,
            false,
            None,
        )
        .is_ok_and(|out| out.success())
    };
    if DEV_LIBRARIES.iter().all(|(name, _)| has(name)) {
        return Ok(Vec::new());
    }
    let packages: Vec<&str> = DEV_LIBRARIES.iter().map(|(_, deb)| *deb).collect();
    if paths.find_tool("apt-get").is_none() || paths.find_tool("pkg-config").is_none() {
        return Err(ForgeError::new(format!(
            "Install pkg-config and the development packages for libimobiledevice, openssl, liblzma, libcurl and libxml2, then run this again (Debian and Ubuntu: sudo apt install pkg-config {}).",
            packages.join(" ")
        )));
    }

    let root = paths.watchos_sysroot();
    let libs = root.join("usr/lib/x86_64-linux-gnu");
    let complete = root.join(".complete");
    if !complete.is_file() {
        let _ = std::fs::remove_dir_all(&root);
        info("Unpacking development libraries for the Watch tools (no root needed)...");
        let tmp = tempfile::tempdir()?;
        let mut plan = vec!["-s", "install", "--no-install-recommends"];
        plan.extend(&packages);
        // The versioned venv package holds pip for systems that ship Python without it.
        let python = run_cmd(
            "python3",
            &[
                "-c",
                "import sys; print('python3.%d-venv' % sys.version_info[1])",
            ],
            None,
            None,
            true,
            true,
            None,
        )?;
        plan.push(python.stdout.trim());
        let plan = run_cmd("apt-get", &plan, None, None, true, true, None)?.stdout;
        let mut download = vec!["download"];
        download.extend(
            plan.lines()
                .filter_map(|l| l.strip_prefix("Inst ")?.split_whitespace().next()),
        );
        run_cmd(
            "apt-get",
            &download,
            Some(tmp.path()),
            None,
            true,
            true,
            None,
        )?;
        std::fs::create_dir_all(&root)?;
        let root_s = root.to_string_lossy().to_string();
        for deb in std::fs::read_dir(tmp.path())?.flatten() {
            let deb = deb.path().to_string_lossy().to_string();
            run_cmd(
                "dpkg-deb",
                &["-x", &deb, &root_s],
                None,
                None,
                true,
                true,
                None,
            )?;
        }
        adapt_sysroot(&root, &libs)?;
        std::fs::write(&complete, "")?;
    }

    let join = |parts: &[PathBuf]| {
        let parts: Vec<String> = parts.iter().map(|p| p.display().to_string()).collect();
        parts.join(":")
    };
    let include = root.join("usr/include");
    Ok(vec![
        (
            "CPATH",
            join(&[
                include.clone(),
                include.join("x86_64-linux-gnu"),
                include.join("libxml2"),
            ]),
        ),
        ("LIBRARY_PATH", libs.display().to_string()),
        ("LD_LIBRARY_PATH", libs.display().to_string()),
        (
            "PKG_CONFIG_PATH",
            join(&[libs.join("pkgconfig"), root.join("usr/share/pkgconfig")]),
        ),
    ])
}

/// Packages expect to live in `/usr`: point their `.pc` files here, and links to libraries the
/// system already has at the system's.
fn adapt_sysroot(root: &Path, libs: &Path) -> Result<()> {
    for entry in std::fs::read_dir(libs.join("pkgconfig"))?.flatten() {
        if entry.path().extension().is_none_or(|e| e != "pc") {
            continue;
        }
        let text = std::fs::read_to_string(entry.path())?;
        let moved = text.replace("=/usr", &format!("={}/usr", root.display()));
        std::fs::write(entry.path(), moved)?;
    }
    #[cfg(unix)]
    for entry in std::fs::read_dir(libs)?.flatten() {
        let path = entry.path();
        let Ok(target) = std::fs::read_link(&path) else {
            continue;
        };
        let system = Path::new("/usr/lib/x86_64-linux-gnu").join(target);
        if !path.exists() && system.exists() {
            std::fs::remove_file(&path)?;
            std::os::unix::fs::symlink(system, &path)?;
        }
    }
    Ok(())
}

/// x86Sim's installer makes a Python environment with `python3 -m venv`, which Debian's Python
/// cannot do without a root-installed package. It accepts one that is already complete.
fn prepare_python(paths: &ForgePaths) -> Result<()> {
    let venv = paths.watchos_home().join("pymobile3-venv");
    let python = venv.join("bin/python").to_string_lossy().to_string();
    let import = ["-c", "import cryptography, pymobiledevice3"];
    if venv.is_dir()
        && run_cmd(&python, &import, None, None, true, false, None).is_ok_and(|o| o.success())
    {
        return Ok(());
    }
    info("Preparing the Watch tools' Python environment...");
    let venv_s = venv.to_string_lossy().to_string();
    let make = ["-m", "venv", "--clear", &venv_s];
    let mut env = paths.build_env();
    if !run_cmd("python3", &make, None, None, true, false, None)?.success() {
        // No pip here either, but its unpacked package can run without being installed.
        let wheels = paths.watchos_sysroot().join("usr/share/python-wheels");
        let pip = std::fs::read_dir(&wheels)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("pip-")))
            .ok_or_else(|| {
                ForgeError::new(
                    "Python cannot make virtual environments. Install its venv module (Debian and Ubuntu: sudo apt install python3-venv), then run this again.",
                )
            })?;
        let make = ["-m", "venv", "--clear", "--without-pip", &venv_s];
        run_cmd("python3", &make, None, None, false, true, None)?;
        env.insert("PYTHONPATH".into(), pip.to_string_lossy().to_string());
    }
    let install = ["-m", "pip", "install", "-q", "pip", "pymobiledevice3"];
    run_cmd(&python, &install, None, Some(&env), false, true, None)?;
    Ok(())
}

/// `iosforge setup --watchos`: x86Sim's app tools and an SDK with the watchOS platforms.
pub fn install_tools(paths: &ForgePaths, xip: Option<&Path>) -> Result<()> {
    if tools_installed(paths) {
        ok("Apple Watch build tools already installed");
        return Ok(());
    }
    let xip = xip.ok_or_else(|| {
        ForgeError::new(
            "The Watch build tools are made from Xcode. Run `iosforge setup --watchos --xcode <Xcode.xip>`.",
        )
    })?;
    let xip = crate::util::canonicalize(xip)
        .map_err(|_| ForgeError::new(format!("Xcode archive not found: {}", xip.display())))?;
    let xip_s = xip.to_string_lossy().to_string();
    let sim = x86sim(paths)?;
    let home = paths.watchos_home();
    std::fs::create_dir_all(&home)?;

    let libraries = dev_library_env(paths)?;
    prepare_python(paths)?;
    info("Installing the Apple Watch build tools (about 20 minutes, 20 GB while it runs, 8 GB after)...");
    let step = |args: &[&str]| {
        let mut command = vec![sim.as_str(), "dev", "setup"];
        command.extend(args);
        run_isolated(paths, &libraries, None, &command)
    };
    step(&["swiftbuild"])?;
    // Left behind by an interrupted setup, and x86Sim cannot replace it.
    if !sdk_installed(paths) {
        let _ = std::fs::remove_dir_all(sdk_bundle(paths));
    }
    step(&["sdk", "--xip", &xip_s])?;
    if !tools_installed(paths) {
        return Err(ForgeError::new(format!(
            "x86Sim's setup finished, but {} is incomplete. Is the .xip a complete Xcode 27?",
            home.display()
        )));
    }

    // Only needed to build the tools, and more than half of the space.
    let mut caches = vec![
        home.join(".cache/xtool"),
        home.join(".cache/org.swift.swiftpm"),
    ];
    let builds = std::fs::read_dir(home.join(".cache/omarchy-apple-dev"));
    caches.extend(builds.into_iter().flatten().flatten().map(|e| e.path()));
    caches.retain(|dir| !home.join(ACTOOL).starts_with(dir));
    for cache in caches {
        let _ = std::fs::remove_dir_all(cache);
    }
    ok("Apple Watch build tools installed");
    Ok(())
}

/// XcodeGen names the project after `name` in its spec, which need not be the one in iosforge.toml.
pub(crate) fn project_file(cfg: &ProjectConfig) -> String {
    let expected = format!("{}.xcodeproj", cfg.name);
    let found = std::fs::read_dir(&cfg.root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".xcodeproj"))
        .max_by_key(|name| *name == expected);
    found.unwrap_or(expected)
}

fn derived_data(cfg: &ProjectConfig, paths: &ForgePaths) -> PathBuf {
    paths.state.join("watchos").join(project_key(cfg))
}

/// Build a scheme of the generated Xcode project and copy its app to `xtool/<app>.app`, where
/// xtool puts it for projects without a Watch app. `target` is as for `iosforge build`.
pub fn xcodebuild(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    target: &str,
    scheme: &str,
    settings: &[String],
) -> Result<PathBuf> {
    require_tools(paths)?;
    let (destination, sdk, name) = match target {
        "simulator" => ("iOS Simulator", "iphonesimulator", cfg.effective_app_name()),
        "device" => ("iOS", "iphoneos", cfg.effective_app_name()),
        "watch-simulator" => ("watchOS Simulator", "watchsimulator", cfg.watch_app_name()),
        _ => ("watchOS", "watchos", cfg.watch_app_name()),
    };
    let derived = derived_data(cfg, paths);
    let built = derived.join(format!("Build/Products/Debug-{sdk}/{name}.app"));
    // Files the app no longer has, such as old test bundles, would stay in it.
    let _ = std::fs::remove_dir_all(&built);
    std::fs::create_dir_all(&derived)?;

    let sim = x86sim(paths)?;
    let project = project_file(cfg);
    let destination = format!("generic/platform={destination}");
    let derived_s = derived.to_string_lossy().to_string();
    let mut command = vec![
        sim.as_str(),
        "tool",
        "xcodebuild",
        "build",
        "-quiet",
        "-project",
        &project,
        "-scheme",
        scheme,
        "-configuration",
        "Debug",
        "-destination",
        &destination,
        "-derivedDataPath",
        &derived_s,
    ];
    if target.ends_with("simulator") {
        command.push("ARCHS=arm64");
    } else {
        // Release signing happens on GitHub's Mac.
        command.extend(["CODE_SIGNING_ALLOWED=NO", "ONLY_ACTIVE_ARCH=NO"]);
    }
    command.extend(settings.iter().map(String::as_str));
    run_isolated(paths, &[], Some(&cfg.root), &command)?;

    if !built.is_dir() {
        return Err(ForgeError::new(format!(
            "The build succeeded without making {}. Check scheme and app_name in iosforge.toml.",
            built.display()
        )));
    }
    let out = cfg.root.join("xtool");
    let app = out.join(format!("{name}.app"));
    std::fs::create_dir_all(&out)?;
    let _ = std::fs::remove_dir_all(&app);
    let (from, to) = (built.to_string_lossy(), app.to_string_lossy());
    run_cmd("cp", &["-a", &from, &to], None, None, true, true, None)?;
    Ok(app)
}

pub fn embedded_watch_app(cfg: &ProjectConfig, app: &Path) -> PathBuf {
    app.join("Watch")
        .join(format!("{}.app", cfg.watch_app_name()))
}

/// App Store Connect refuses an app whose Watch app has another version or names another iPhone app.
pub fn verify_embedded_watch_app(
    cfg: &ProjectConfig,
    app: &Path,
    phone: &plist::Dictionary,
    target: &str,
) -> Result<()> {
    let bundle = embedded_watch_app(cfg, app);
    let watch = verify_app_bundle(&bundle, &format!("watch-{target}"), &[], &[])?;
    let text = |dict: &plist::Dictionary, key: &str| {
        dict.get(key)
            .and_then(|v| v.as_string())
            .unwrap_or_default()
            .to_string()
    };
    for (key, phone_key) in [
        ("CFBundleVersion", "CFBundleVersion"),
        ("CFBundleShortVersionString", "CFBundleShortVersionString"),
        ("WKCompanionAppBundleIdentifier", "CFBundleIdentifier"),
    ] {
        let (ours, wanted) = (text(&watch, key), text(phone, phone_key));
        if ours != wanted {
            return Err(ForgeError::new(format!(
                "The Watch app's {key} is '{ours}', but the iPhone app's {phone_key} is '{wanted}'. They must match."
            )));
        }
    }
    Ok(())
}

fn has_device(list: &str, name: &str) -> bool {
    list.split_whitespace().any(|word| word == name)
}

/// Whether the two devices are each other's pair, from `x86sim list pairs --json`.
fn are_paired(json: &str, phone: &str, watch: &str) -> bool {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(json) else {
        return false;
    };
    let pairs = json.get("pairs").and_then(|p| p.as_array());
    pairs.into_iter().flatten().any(|pair| {
        let is = |side: &str, name: &str| {
            pair.pointer(&format!("/{side}/name"))
                .and_then(|v| v.as_str())
                == Some(name)
        };
        is("phone", phone) && is("watch", watch)
    })
}

/// Pair the devices if they are not. Pairing applies when they next boot.
fn ensure_paired(cfg: &ProjectConfig, paths: &ForgePaths) -> Result<()> {
    let (phone, watch) = (&cfg.sim.device_name, cfg.watch_device_name());
    let pairs = sim_out(paths, &["list", "pairs", "--json"])?;
    if are_paired(&pairs, phone, &watch) {
        return Ok(());
    }
    info(&format!("Pairing '{watch}' with '{phone}'..."));
    for device in [phone, &watch] {
        if is_running(paths, device) {
            sim_cmd(paths, &["stop", device])?;
        }
    }
    let folder = |name: &str| format!("device-a64-{name}");
    sim_cmd(paths, &["pair", &folder(&watch), &folder(phone)])
}

/// The Watch part of `iosforge sim setup`. The simulated iPhone exists already.
pub fn sim_setup_watch(cfg: &ProjectConfig, paths: &ForgePaths) -> Result<()> {
    let runtime = &cfg.watchos.runtime;
    let installed = dirs::home_dir()
        .and_then(|home| std::fs::read_dir(home.join(".local/share/x86sim/runtimes")).ok())
        .is_some_and(|entries| {
            entries.flatten().any(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with("watchos-") && name.contains(runtime.as_str())
            })
        });
    if installed {
        ok(&format!("watchOS runtime {runtime} already installed"));
    } else {
        info(&format!(
            "Fetching watchOS simulator runtime {runtime} (14 GB)..."
        ));
        sim_cmd(paths, &["runtime", "fetch", runtime])?;
    }
    let watch = cfg.watch_device_name();
    if has_device(&sim_out(paths, &["device", "list"])?, &watch) {
        ok(&format!("Simulated Watch '{watch}' already exists"));
    } else {
        let model = &cfg.watchos.device_model;
        info(&format!("Creating simulated Watch '{watch}' ({model})..."));
        sim_cmd(paths, &["device", "create", "--model", model, &watch])?;
    }
    ensure_paired(cfg, paths)?;
    if !tools_installed(paths) {
        warn("The Watch build tools are not installed yet. Run `iosforge setup --watchos --xcode <Xcode.xip>`.");
    }
    Ok(())
}

pub fn watch_device_exists(cfg: &ProjectConfig, paths: &ForgePaths) -> bool {
    sim_out(paths, &["device", "list"]).is_ok_and(|l| has_device(&l, &cfg.watch_device_name()))
}

/// Boot the simulated Watch together with the iPhone it is paired with.
pub fn boot_pair(cfg: &ProjectConfig, paths: &ForgePaths) -> Result<()> {
    if !watch_device_exists(cfg, paths) {
        return Err(ForgeError::new(format!(
            "The simulated Watch '{}' does not exist. Run `iosforge sim setup`.",
            cfg.watch_device_name()
        )));
    }
    ensure_paired(cfg, paths)?;
    // One after the other: x86Sim refuses a boot while the other keeps the machine busy.
    boot_device(paths, &cfg.sim.device_name)?;
    boot_device(paths, &cfg.watch_device_name())
}

fn bundle_id(app: &Path) -> Result<String> {
    plist::Value::from_file(app.join("Info.plist"))
        .ok()
        .and_then(|v| {
            let id = v.as_dictionary()?.get("CFBundleIdentifier")?;
            Some(id.as_string()?.to_string())
        })
        .ok_or_else(|| ForgeError::new(format!("No bundle identifier in {}", app.display())))
}

/// Open an app. A paired Watch may refuse for a moment after an install, while it registers the app.
fn launch(paths: &ForgePaths, device: &str, id: &str) -> Result<()> {
    let args = ["--phone", device, "launch", id];
    for _ in 0..if cfg!(test) { 1 } else { 12 } {
        if sim_out(paths, &args).is_ok() {
            return Ok(());
        }
        std::thread::sleep(PAUSE);
    }
    sim_cmd(paths, &args)
}

/// `iosforge sim test-watch`: install the iPhone app and its Watch app on a paired iPhone and
/// Watch, check that both open and stay open, then run the project's own Watch test.
pub fn sim_test_watch(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    out_dir: Option<&Path>,
    keep_running: bool,
) -> Result<()> {
    if !cfg.has_watch_app() {
        return Err(ForgeError::new(
            "This project has no Watch app. Set `scheme` under [watchos] in iosforge.toml.",
        ));
    }
    require_tools(paths)?;
    let (phone, watch) = (cfg.sim.device_name.clone(), cfg.watch_device_name());
    let _phone_lock = lock_device(paths, &phone)?;
    let _watch_lock = lock_device(paths, &watch)?;
    let were_running = [&phone, &watch].map(|device| is_running(paths, device));

    let results = out_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| paths.state.join("sim-watch").join(project_key(cfg)));
    let _ = std::fs::remove_dir_all(&results);
    std::fs::create_dir_all(&results)?;
    let file = |name: &str| results.join(name).to_string_lossy().to_string();

    let run = (|| -> Result<()> {
        let app = run_build(cfg, paths, "simulator", None, &[], true)?;
        let watch_app = embedded_watch_app(cfg, &app);
        let (app_s, watch_app_s) = (
            app.to_string_lossy().to_string(),
            watch_app.to_string_lossy().to_string(),
        );
        let apps = [
            (&phone, bundle_id(&app)?, &app_s),
            (&watch, bundle_id(&watch_app)?, &watch_app_s),
        ];

        boot_pair(cfg, paths)?;
        // Removing the iPhone app also removes the Watch app, so this is one loop, not two steps each.
        for (device, id, _) in &apps {
            let _ = sim_out(paths, &["--phone", device, "uninstall", id]);
        }
        for (device, _, path) in &apps {
            sim_cmd(paths, &["--phone", device, "install", path])?;
        }
        for (device, id, _) in &apps {
            launch(paths, device, id)?;
        }
        std::thread::sleep(PAUSE);
        for (device, id, _) in &apps {
            let running = sim_out(paths, &["--phone", device, "ps", id])?;
            let shot = file(&format!("{device}.png"));
            let _ = sim_out(paths, &["--phone", device, "screenshot", &shot]);
            if !running.contains(id.as_str()) {
                return Err(ForgeError::new(format!(
                    "{id} opened on '{device}' and then quit. See `iosforge x86sim --phone {device} logs {id}`."
                )));
            }
        }
        ok("Both apps opened and stayed open");

        if cfg.watchos.test_command.is_empty() {
            warn("No test_command under [watchos], so only opening the apps was tested.");
        } else {
            let command = cfg
                .watchos
                .test_command
                .replace("{phone}", &phone)
                .replace("{watch}", &watch)
                .replace("{app}", &app_s)
                .replace("{watch_app}", &watch_app_s)
                .replace("{out}", &file("test"));
            info(&format!("Running Watch test command: {command}"));
            paths.run_shell(&command, &cfg.root)?;
        }
        ok(&format!(
            "Watch tests passed (artifacts in {})",
            results.display()
        ));
        Ok(())
    })();

    if !keep_running {
        for (device, was_running) in [&phone, &watch].into_iter().zip(were_running) {
            if !was_running {
                let _ = sim_out(paths, &["stop", device]);
            }
        }
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_pair_by_both_names() {
        let json = r#"{"pairs":[{"watch":{"name":"a-watch"},"phone":{"name":"a"}}]}"#;
        assert!(are_paired(json, "a", "a-watch"));
        assert!(!are_paired(json, "b", "a-watch"));
        assert!(!are_paired("== Device Pairs ==", "a", "a-watch"));
    }

    #[cfg(unix)]
    #[test]
    fn unpacked_libraries_point_at_their_folder_or_the_system() {
        let tmp = tempfile::tempdir().unwrap();
        let libs = tmp.path().join("usr/lib/x86_64-linux-gnu");
        std::fs::create_dir_all(libs.join("pkgconfig/personality.d")).unwrap();
        let pc = libs.join("pkgconfig/a.pc");
        std::fs::write(&pc, "prefix=/usr\nCflags: -I${prefix}/include\n").unwrap();
        std::os::unix::fs::symlink("missing.so.1", libs.join("missing.so")).unwrap();
        adapt_sysroot(tmp.path(), &libs).unwrap();
        let text = std::fs::read_to_string(&pc).unwrap();
        assert!(text.starts_with(&format!("prefix={}/usr\n", tmp.path().display())));
    }

    #[test]
    fn embedded_watch_app_must_match_the_iphone_app() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = crate::config::detect_project_config(tmp.path());
        cfg.watchos.scheme = "SkyWatch".into();
        let app = tmp.path().join("Sky.app");
        let dict = |version: &str, platform: &str| {
            let mut dict = plist::Dictionary::new();
            for (key, value) in [
                ("CFBundleIdentifier", "org.sky"),
                ("WKCompanionAppBundleIdentifier", "org.sky"),
                ("CFBundleShortVersionString", "1.0"),
                ("CFBundleVersion", version),
            ] {
                dict.insert(key.into(), plist::Value::String(value.into()));
            }
            let platforms = vec![plist::Value::String(platform.into())];
            dict.insert(
                "CFBundleSupportedPlatforms".into(),
                plist::Value::Array(platforms),
            );
            dict
        };
        let phone = dict("7", "iPhoneSimulator");
        let check = || verify_embedded_watch_app(&cfg, &app, &phone, "simulator");
        assert!(check().is_err(), "no Watch app inside");

        let watch = embedded_watch_app(&cfg, &app);
        std::fs::create_dir_all(&watch).unwrap();
        let write = |d: plist::Dictionary| {
            plist::Value::Dictionary(d)
                .to_file_xml(watch.join("Info.plist"))
                .unwrap()
        };
        write(dict("7", "WatchSimulator"));
        check().unwrap();
        write(dict("6", "WatchSimulator"));
        assert!(check().unwrap_err().to_string().contains("CFBundleVersion"));
        write(dict("7", "WatchOS"));
        assert!(check().is_err(), "a device build in a simulator app");
    }

    #[test]
    fn without_the_tools_the_error_says_how_to_get_them() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = crate::config::detect_project_config(tmp.path());
        cfg.watchos.scheme = "SkyWatch".into();
        let paths = ForgePaths {
            home: tmp.path().join("h"),
            state: tmp.path().join("s"),
            signing_dir: tmp.path().join("k"),
        };
        let err = sim_test_watch(&cfg, &paths, None, false).unwrap_err();
        assert!(err.to_string().contains("setup --watchos"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn builds_in_its_own_home_and_tests_both_devices() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        let mut cfg = crate::config::detect_project_config(&root);
        cfg.name = "Sky".into();
        cfg.build.app_name = "Sky".into();
        cfg.build.scheme = "Sky".into();
        cfg.sim.device_name = "sky".into();
        cfg.watchos.scheme = "SkyWatch".into();
        cfg.watchos.test_command = "echo {phone} {watch} > said".into();
        let paths = ForgePaths {
            home: tmp.path().join("h"),
            state: tmp.path().join("s"),
            signing_dir: tmp.path().join("k"),
        };
        for dir in [
            ".swiftpm/swift-sdks/darwin.artifactbundle/Developer/Platforms/WatchOS.platform",
            ".swiftpm/swift-sdks/darwin.artifactbundle/Developer/Platforms/WatchSimulator.platform",
            ".local/share/omarchy-apple-dev/swiftbuild",
        ] {
            std::fs::create_dir_all(paths.watchos_home().join(dir)).unwrap();
        }
        assert!(!tools_installed(&paths));
        for file in [
            ACTOOL,
            ".swiftpm/swift-sdks/darwin.artifactbundle/toolset-swb.json",
        ] {
            let file = paths.watchos_home().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        let calls = crate::simulator::tests::fake_tools(&paths);
        // An x86sim that builds the app, knows the Watch, and lists the apps as running.
        let plist = |id: &str, platform: &str| {
            format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>WKCompanionAppBundleIdentifier</key><string>org.sky</string><key>CFBundleSupportedPlatforms</key><array><string>{platform}</string></array></dict></plist>")
        };
        let script = format!(
            r#"#!/bin/sh
echo "$HOME|$*" >> '{calls}'
case "$*" in
  "device list") echo "device-a64-sky sky"; echo "device-a64-sky-watch sky-watch";;
  *" ps "*) echo "1 $4";;
  "tool xcodebuild"*)
    while [ $# -gt 0 ]; do [ "$1" = -derivedDataPath ] && dd="$2"; shift; done
    app="$dd/Build/Products/Debug-iphonesimulator/Sky.app"
    mkdir -p "$app/Watch/SkyWatch.app"
    echo '{phone}' > "$app/Info.plist"
    echo '{watch}' > "$app/Watch/SkyWatch.app/Info.plist";;
esac
"#,
            calls = calls.display(),
            phone = plist("org.sky", "iPhoneSimulator"),
            watch = plist("org.sky.watchkitapp", "WatchSimulator"),
        );
        std::fs::write(paths.home.join("bin/x86sim"), script).unwrap();

        sim_test_watch(&cfg, &paths, None, false).unwrap();
        let said = std::fs::read_to_string(root.join("said")).unwrap();
        assert_eq!(said, "sky sky-watch\n");
        let calls = std::fs::read_to_string(&calls).unwrap();
        let build = calls.lines().find(|l| l.contains("xcodebuild")).unwrap();
        let home = paths.watchos_home();
        assert!(
            build.starts_with(&format!("{}|", home.display())),
            "{build}"
        );
        for wanted in [
            "|pair device-a64-sky-watch device-a64-sky",
            "|--phone sky launch org.sky",
            "|--phone sky-watch launch org.sky.watchkitapp",
            "|stop sky",
            "|stop sky-watch",
        ] {
            assert!(
                calls.lines().any(|l| l.ends_with(wanted)),
                "{wanted}\n{calls}"
            );
        }
    }
}
