//! Command-line interface, shared by the `iosforge` binary and the desktop app.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::builder::{run_build, run_check};
use crate::config::load_project_config;
use crate::deploy::run_deploy;
use crate::doctor::{print_doctor_report, run_doctor};
use crate::error::ForgeError;
use crate::paths::{
    ForgePaths, DEFAULT_SWIFT_VERSION, DEFAULT_X86SIM_VERSION, DEFAULT_XCODEGEN_VERSION,
    DEFAULT_XTOOL_VERSION,
};
use crate::scaffold::{adopt_project, init_project};
use crate::ship::{ship_local, store_local_api_key, ShipOptions};
use crate::signing::{
    get_signing_status, request_certificate, store_asc_credentials, store_certificate,
};
use crate::simulator::{boot_device, sim_hub, sim_passthrough, sim_setup, sim_test};
use crate::toolchain::run_setup;
use crate::update::{remind, run_update};
use crate::util::{err, run_cmd};
use crate::watcher::{install_systemd_timer, print_watch_status, run_watch_once};
use crate::watchos;
use crate::web::{access_key, run_web, UiOptions};

#[derive(Parser)]
#[command(
    name = "iosforge",
    version,
    about = "Build, simulate, test, and deploy iOS apps from Linux and Windows (WSL 2) without a Mac."
)]
struct Cli {
    /// Override iosforge toolchain home (default: ~/.local/share/iosforge)
    #[arg(long, global = true)]
    home: Option<PathBuf>,

    /// Run as if started in this project directory
    #[arg(short = 'C', long = "dir", global = true)]
    project_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Check toolchain, simulator, signing, and project readiness
    Doctor {
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Install Swift, xtool, and XcodeGen (and optionally Xcode .xip)
    Setup {
        /// Path to downloaded Xcode.xip to install into xtool
        #[arg(long)]
        xcode: Option<PathBuf>,
        /// Install the Apple Watch build tools, made from the same Xcode.xip
        #[arg(long)]
        watchos: bool,
        #[arg(long, default_value = DEFAULT_SWIFT_VERSION)]
        swift_version: String,
        #[arg(long, default_value = DEFAULT_XTOOL_VERSION)]
        xtool_version: String,
        #[arg(long, default_value = DEFAULT_XCODEGEN_VERSION)]
        xcodegen_version: String,
    },
    /// Scaffold a new iOS project ready to build, test, and deploy
    Init {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        bundle_id: Option<String>,
        #[arg(long, default_value = "")]
        team_id: String,
        #[arg(long)]
        force: bool,
    },
    /// Add iosforge.toml (and optional CI/deploy workflows) to an existing iOS repo
    Adopt {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        with_workflows: bool,
        #[arg(long, default_value = "")]
        team_id: String,
        #[arg(long)]
        force: bool,
    },
    /// Run fast local checks (pure Swift packages and custom guard commands)
    Check,
    /// Generate Xcode project and build the iOS app with xtool
    Build {
        #[arg(long, default_value = "simulator", value_parser = ["simulator", "device", "watch-simulator", "watch-device"])]
        target: String,
        #[arg(long)]
        scheme: Option<String>,
        #[arg(long)]
        no_verify: bool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        extra: Vec<String>,
    },
    /// Manage and test on the simulated iPhone (x86Sim)
    Sim {
        /// Use the simulated Apple Watch (start, stop, screenshot, ui)
        #[arg(long)]
        watch: bool,
        #[command(subcommand)]
        command: SimCommands,
    },
    /// Automatically test every new local commit in the background
    Watch {
        #[command(subcommand)]
        command: WatchCommands,
    },
    /// Manage Apple Development certificate and App Store Connect GitHub secrets
    Signing {
        #[command(subcommand)]
        command: SigningCommands,
    },
    /// Run GitHub CI snapshot or push clean HEAD to TestFlight
    Deploy {
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        main: bool,
        /// Build, sign and upload to TestFlight on this machine, without GitHub
        #[arg(long, conflicts_with_all = ["main", "workflow"])]
        local: bool,
        /// With --local: go on although Apple's terms allow its SDKs only on Apple computers
        #[arg(long, requires = "local")]
        accept_risk: bool,
        /// With --local: default is one more than the last
        #[arg(long, requires = "local")]
        build_number: Option<u64>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Start the self-hosted web interface
    Ui {
        /// Address to listen on; use 0.0.0.0 to reach it from other devices (HTTPS)
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 7390)]
        port: u16,
        #[arg(long)]
        no_open: bool,
        /// Plain HTTP on a network address, only for use behind an HTTPS proxy
        #[arg(long)]
        insecure_http: bool,
        /// Extra host name browsers use to reach this server (repeatable)
        #[arg(long = "allow-host")]
        allow_hosts: Vec<String>,
    },
    /// Show the web sign-in key
    Key {
        /// Replace the key and sign everyone out
        #[arg(long)]
        reset: bool,
    },
    /// Install the newest iosforge release
    Update {
        /// Only say whether there is a newer version
        #[arg(long)]
        check: bool,
    },
    /// Run the managed xtool binary with iosforge PATH
    Xtool {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run the managed x86sim binary with iosforge PATH
    X86sim {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum SimCommands {
    Setup {
        #[arg(long)]
        device: Option<String>,
        /// Default: device_model in iosforge.toml
        #[arg(long)]
        model: Option<String>,
        /// Default: ios_runtime in iosforge.toml
        #[arg(long)]
        runtime: Option<String>,
        #[arg(long, default_value = DEFAULT_X86SIM_VERSION)]
        x86sim_version: String,
    },
    Hub,
    List,
    Start,
    Stop,
    Test {
        #[arg(long)]
        only_testing: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        keep_running: bool,
    },
    /// Test the Watch app together with its iPhone app on a paired iPhone and Watch
    TestWatch {
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        keep_running: bool,
    },
    Screenshot {
        output: String,
    },
    Ui {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum WatchCommands {
    Install,
    Run {
        #[arg(long)]
        skip_sim: bool,
        /// Test failed commits again
        #[arg(long)]
        retry_failed: bool,
    },
    Status,
}

#[derive(Subcommand)]
enum SigningCommands {
    Request {
        #[arg(long)]
        cn: Option<String>,
    },
    Store {
        cer: PathBuf,
        #[arg(long)]
        repo: Option<String>,
    },
    Asc {
        #[arg(long)]
        key_id: String,
        #[arg(long)]
        issuer_id: String,
        #[arg(long)]
        p8: PathBuf,
        /// Keep the key on this machine for `deploy --local` instead of in GitHub secrets
        #[arg(long)]
        local: bool,
        #[arg(long)]
        repo: Option<String>,
    },
    Status {
        #[arg(long)]
        repo: Option<String>,
    },
}

fn dispatch(cli: Cli) -> Result<i32, ForgeError> {
    let paths = ForgePaths::resolve(cli.home.as_deref());
    let proj_dir = cli.project_dir.as_deref();

    match cli.command {
        Commands::Doctor { json } => {
            let results = run_doctor(&paths, proj_dir);
            Ok(print_doctor_report(&results, json))
        }
        Commands::Setup {
            xcode,
            watchos,
            swift_version,
            xtool_version,
            xcodegen_version,
        } => {
            if watchos {
                watchos::install_tools(&paths, xcode.as_deref())?;
                return Ok(0);
            }
            run_setup(
                &paths,
                xcode.as_deref(),
                &swift_version,
                &xtool_version,
                &xcodegen_version,
            )?;
            Ok(0)
        }
        Commands::Init {
            path,
            name,
            bundle_id,
            team_id,
            force,
        } => {
            init_project(
                &path,
                name.as_deref(),
                bundle_id.as_deref(),
                &team_id,
                force,
            )?;
            Ok(0)
        }
        Commands::Adopt {
            path,
            with_workflows,
            team_id,
            force,
        } => {
            adopt_project(&path, with_workflows, &team_id, force)?;
            Ok(0)
        }
        Commands::Check => {
            let cfg = load_project_config(proj_dir, false)?;
            run_check(&cfg, &paths)?;
            Ok(0)
        }
        Commands::Build {
            target,
            scheme,
            no_verify,
            extra,
        } => {
            let cfg = load_project_config(proj_dir, false)?;
            run_build(&cfg, &paths, &target, scheme.as_deref(), &extra, !no_verify)?;
            Ok(0)
        }
        Commands::Sim { watch, command } => {
            let cfg = load_project_config(proj_dir, false)?;
            let watch_name = cfg.watch_device_name();
            let device = if watch {
                &watch_name
            } else {
                &cfg.sim.device_name
            };
            match command {
                SimCommands::Setup {
                    device,
                    model,
                    runtime,
                    x86sim_version,
                } => {
                    let dev = device.as_deref().unwrap_or(&cfg.sim.device_name);
                    let model = model.as_deref().unwrap_or(&cfg.sim.device_model);
                    let runtime = runtime.as_deref().unwrap_or(&cfg.sim.ios_runtime);
                    sim_setup(&paths, dev, model, runtime, &x86sim_version)?;
                    if cfg.has_watch_app() {
                        watchos::sim_setup_watch(&cfg, &paths)?;
                    }
                }
                SimCommands::Hub => sim_hub(&paths)?,
                SimCommands::List => {
                    sim_passthrough(&cfg, &paths, &["device".into(), "list".into()], None)?
                }
                SimCommands::Start if watch => watchos::boot_pair(&cfg, &paths)?,
                SimCommands::Start => boot_device(&paths, device)?,
                SimCommands::Stop => {
                    sim_passthrough(&cfg, &paths, &["stop".into(), device.clone()], None)?
                }
                SimCommands::TestWatch { out, keep_running } => {
                    watchos::sim_test_watch(&cfg, &paths, out.as_deref(), keep_running)?;
                }
                SimCommands::Test {
                    only_testing,
                    out,
                    keep_running,
                } => {
                    sim_test(
                        &cfg,
                        &paths,
                        only_testing.as_deref(),
                        out.as_deref(),
                        keep_running,
                    )?;
                }
                SimCommands::Screenshot { output } => {
                    sim_passthrough(&cfg, &paths, &["screenshot".into(), output], Some(device))?;
                }
                SimCommands::Ui { args } => {
                    if args.is_empty() {
                        return Err(ForgeError::new(
                            "Provide an x86sim UI subcommand, e.g. `iosforge sim ui snapshot`.",
                        ));
                    }
                    sim_passthrough(&cfg, &paths, &args, Some(device))?;
                }
            }
            Ok(0)
        }
        Commands::Watch { command } => {
            let cfg = load_project_config(proj_dir, false)?;
            match command {
                WatchCommands::Install => install_systemd_timer(&cfg, &paths)?,
                WatchCommands::Run {
                    skip_sim,
                    retry_failed,
                } => {
                    run_watch_once(&cfg, &paths, skip_sim, retry_failed)?;
                }
                WatchCommands::Status => print_watch_status(&cfg, &paths),
            }
            Ok(0)
        }
        Commands::Signing { command } => {
            let cfg = load_project_config(proj_dir, false)?;
            match command {
                SigningCommands::Request { cn } => {
                    let (_, csr) = request_certificate(&cfg, &paths, cn.as_deref())?;
                    println!("\nNext steps (requires $99/year Apple Developer Program account):");
                    println!(
                        "  1. Open https://developer.apple.com/account/resources/certificates/add"
                    );
                    println!(
                        "  2. Choose 'Apple Development' and upload: {}",
                        csr.display()
                    );
                    println!("  3. Download the issued .cer file, then run: iosforge signing store /path/to/development.cer");
                    Ok(0)
                }
                SigningCommands::Store { cer, repo } => {
                    store_certificate(&cfg, &paths, &cer, repo.as_deref())?;
                    Ok(0)
                }
                SigningCommands::Asc {
                    key_id,
                    issuer_id,
                    p8,
                    local,
                    repo,
                } => {
                    if local {
                        store_local_api_key(&cfg, &paths, &key_id, &issuer_id, &p8)?;
                        return Ok(0);
                    }
                    store_asc_credentials(&cfg, &paths, &key_id, &issuer_id, &p8, repo.as_deref())?;
                    Ok(0)
                }
                SigningCommands::Status { repo } => {
                    let st = get_signing_status(&cfg, &paths, repo.as_deref());
                    println!(
                        "Local key: {}",
                        if st.local_key {
                            format!("present ({})", st.local_key_path)
                        } else {
                            "missing".to_string()
                        }
                    );
                    let mut missing = 0;
                    for s in &st.secrets {
                        if s.ready {
                            println!("  READY    {}", s.name);
                        } else {
                            println!("  MISSING  {}", s.name);
                            missing += 1;
                        }
                    }
                    Ok(if missing == 0 { 0 } else { 1 })
                }
            }
        }
        Commands::Deploy {
            workflow,
            main,
            local,
            accept_risk,
            build_number,
            dry_run,
        } => {
            let cfg = load_project_config(proj_dir, false)?;
            if local {
                let opts = ShipOptions {
                    dry_run,
                    accept_risk,
                    build_number,
                };
                ship_local(&cfg, &paths, &opts)?;
                return Ok(0);
            }
            run_deploy(&cfg, &paths, workflow.as_deref(), main, dry_run)
        }
        Commands::Ui {
            host,
            port,
            no_open,
            insecure_http,
            allow_hosts,
        } => {
            let opts = UiOptions {
                host,
                port,
                open_browser: !no_open,
                insecure_http,
                allow_hosts,
            };
            run_web(paths, proj_dir, opts)?;
            Ok(0)
        }
        Commands::Key { reset } => {
            println!("{}", access_key(&paths, reset)?);
            Ok(0)
        }
        Commands::Update { check } => {
            run_update(&paths, check)?;
            Ok(0)
        }
        Commands::Xtool { args } => {
            if paths.find_tool("xtool").is_none() {
                return Err(ForgeError::new(
                    "xtool is not installed. Run `iosforge doctor`.",
                ));
            }
            let (prog, prefix) = paths.tool_cmd("xtool");
            let mut all: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
            for a in &args {
                all.push(a.as_str());
            }
            run_cmd(
                &prog,
                &all,
                None,
                Some(&paths.build_env()),
                false,
                true,
                None,
            )?;
            Ok(0)
        }
        Commands::X86sim { args } => {
            if paths.find_tool("x86sim").is_none() {
                return Err(ForgeError::new(
                    "x86sim is not installed. Run `iosforge doctor`.",
                ));
            }
            let (prog, prefix) = paths.tool_cmd("x86sim");
            let mut all: Vec<&str> = prefix.iter().map(|s| s.as_str()).collect();
            for a in &args {
                all.push(a.as_str());
            }
            run_cmd(
                &prog,
                &all,
                None,
                Some(&paths.build_env()),
                false,
                true,
                None,
            )?;
            Ok(0)
        }
    }
}

/// Parse the process arguments, run the command, and return its exit code.
pub fn run() -> ExitCode {
    let cli = Cli::parse();
    let paths = ForgePaths::resolve(cli.home.as_deref());
    let quiet = matches!(
        cli.command,
        Commands::Update { .. }
            | Commands::Ui { .. }
            | Commands::Key { .. }
            | Commands::Xtool { .. }
            | Commands::X86sim { .. }
    );
    let result = dispatch(cli);
    if !quiet {
        remind(&paths);
    }
    match result {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(e) => {
            err(&e.to_string());
            ExitCode::from(e.exit_code().clamp(1, 255) as u8)
        }
    }
}
