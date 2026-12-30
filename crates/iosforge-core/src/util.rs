//! Subprocess, hashing, and terminal output helpers.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::error::{ForgeError, Result};

#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CmdOutput {
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

pub fn info(msg: &str) {
    println!("==> {msg}");
}

pub fn ok(msg: &str) {
    println!("ok      {msg}");
}

pub fn warn(msg: &str) {
    eprintln!("warn    {msg}");
}

pub fn err(msg: &str) {
    eprintln!("error   {msg}");
}

pub fn run_cmd(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    env: Option<&HashMap<String, String>>,
    capture: bool,
    check: bool,
    input: Option<&str>,
) -> Result<CmdOutput> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    if let Some(map) = env {
        cmd.envs(map);
    }

    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    if capture {
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ForgeError::new(format!("Command not found: {program}"))
        } else {
            ForgeError::new(format!("Failed to launch {program}: {e}"))
        }
    })?;

    if let Some(text) = input {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| ForgeError::new(format!("Failed to write stdin to {program}: {e}")))?;
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| ForgeError::new(format!("Failed waiting for {program}: {e}")))?;

    let code = output.status.code().unwrap_or(1);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if check && code != 0 {
        let mut detail = String::new();
        if capture {
            let combined = format!("{stdout}\n{stderr}");
            let trimmed = combined.trim();
            if !trimmed.is_empty() {
                let tail: Vec<&str> = trimmed.lines().rev().take(25).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                detail = format!("\n{}", tail.join("\n"));
            }
        }
        return Err(ForgeError::with_code(
            format!(
                "Command failed (exit {code}): {program} {}{detail}",
                args.join(" ")
            ),
            code,
        ));
    }

    Ok(CmdOutput {
        code,
        stdout,
        stderr,
    })
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub fn set_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(perms.mode() | 0o111);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub fn set_mode_600(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub fn set_mode_700(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub fn expand_tilde(raw: &str) -> std::path::PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    } else if raw == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    std::path::PathBuf::from(raw)
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            std::fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

/// `std::fs::canonicalize` without the Windows `\\?\` prefix, which git and cmd cannot read.
pub fn canonicalize(path: &Path) -> std::io::Result<std::path::PathBuf> {
    let full = std::fs::canonicalize(path)?;
    match full.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(plain) if !plain.starts_with("UNC\\") => Ok(plain.into()),
        _ => Ok(full),
    }
}
