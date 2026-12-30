//! Apple Development certificate and App Store Connect secret management (`iosforge signing`).

use std::path::{Path, PathBuf};

use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::config::{slugify, ProjectConfig};
use crate::error::{ForgeError, Result};
use crate::paths::ForgePaths;
use crate::util::{ok, run_cmd, set_mode_600, set_mode_700};

pub const REQUIRED_SECRETS: [&str; 5] = [
    "DEV_CERT_P12_BASE64",
    "DEV_CERT_PASSWORD",
    "ASC_KEY_ID",
    "ASC_ISSUER_ID",
    "ASC_PRIVATE_KEY",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretState {
    pub name: String,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SigningStatus {
    pub local_key: bool,
    pub local_key_path: String,
    pub csr_exists: bool,
    pub csr_path: String,
    pub gh_available: bool,
    pub gh_repo_connected: bool,
    pub gh_error: String,
    pub secrets: Vec<SecretState>,
}

pub fn signing_dir_for(cfg: &ProjectConfig, paths: &ForgePaths) -> PathBuf {
    paths.signing_dir.join(slugify(&cfg.name))
}

fn crypto_backend(paths: &ForgePaths) -> Result<&'static str> {
    if paths.find_tool("openssl").is_some() {
        return Ok("openssl");
    }
    if paths.find_tool("certtool").is_some() {
        return Ok("certtool");
    }
    Err(ForgeError::new(
        "Neither `openssl` nor `certtool` is installed. Install openssl to manage signing certificates.",
    ))
}

fn random_password() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn request_certificate(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    cn: Option<&str>,
) -> Result<(PathBuf, PathBuf)> {
    let sdir = signing_dir_for(cfg, paths);
    std::fs::create_dir_all(&sdir)?;
    set_mode_700(&sdir)?;

    let key_path = sdir.join("development.key");
    let csr_path = sdir.join("development.certSigningRequest");
    if key_path.exists() {
        return Err(ForgeError::new(format!(
            "Private key already exists at {}. Move or back it up before creating a new one (overwriting invalidates the Apple certificate issued for it).",
            key_path.display()
        )));
    }

    let default_cn = if cfg.deploy.signing_cn.is_empty() {
        format!("{} CI", cfg.name)
    } else {
        cfg.deploy.signing_cn.clone()
    };
    let common_name = cn.filter(|s| !s.is_empty()).unwrap_or(&default_cn);
    let backend = crypto_backend(paths)?;
    let env = paths.build_env();
    let key_s = key_path.to_string_lossy().to_string();
    let csr_s = csr_path.to_string_lossy().to_string();

    if backend == "openssl" {
        run_cmd(
            "openssl",
            &["genrsa", "-out", &key_s, "2048"],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
        set_mode_600(&key_path)?;
        let subj = format!("/CN={common_name}");
        run_cmd(
            "openssl",
            &[
                "req", "-new", "-key", &key_s, "-out", &csr_s, "-subj", &subj,
            ],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
    } else {
        run_cmd(
            "certtool",
            &[
                "--generate-privkey",
                "--key-type=rsa",
                "--bits=2048",
                "--no-text",
                "--outfile",
                &key_s,
            ],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
        set_mode_600(&key_path)?;
        let tmp = tempfile::tempdir()?;
        let tpl = tmp.path().join("req.cfg");
        std::fs::write(&tpl, format!("cn = \"{common_name}\"\n"))?;
        let tpl_s = tpl.to_string_lossy().to_string();
        run_cmd(
            "certtool",
            &[
                "--generate-request",
                "--load-privkey",
                &key_s,
                "--no-text",
                "--outfile",
                &csr_s,
                "--template",
                &tpl_s,
            ],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
    }

    ok(&format!(
        "Generated private key (kept local, never committed): {}",
        key_path.display()
    ));
    ok(&format!("Generated CSR: {}", csr_path.display()));
    Ok((key_path, csr_path))
}

pub fn build_p12_from_cer(
    cer_path: &Path,
    key_path: &Path,
    paths: &ForgePaths,
    friendly_name: &str,
) -> Result<(Vec<u8>, String)> {
    if !cer_path.is_file() {
        return Err(ForgeError::new(format!(
            "Certificate file not found: {}",
            cer_path.display()
        )));
    }
    if !key_path.is_file() {
        return Err(ForgeError::new(format!(
            "Private key not found at {}. Run `iosforge signing request` first.",
            key_path.display()
        )));
    }

    let backend = crypto_backend(paths)?;
    let env = paths.build_env();
    let password = random_password();
    let tmp = tempfile::tempdir()?;
    set_mode_700(tmp.path())?;

    let cert_pem = tmp.path().join("cert.pem");
    let p12_path = tmp.path().join("development.p12");
    let cer_s = cer_path.to_string_lossy().to_string();
    let key_s = key_path.to_string_lossy().to_string();
    let pem_s = cert_pem.to_string_lossy().to_string();
    let p12_s = p12_path.to_string_lossy().to_string();

    if backend == "openssl" {
        let conv = run_cmd(
            "openssl",
            &["x509", "-inform", "DER", "-in", &cer_s, "-out", &pem_s],
            None,
            Some(&env),
            true,
            false,
            None,
        )?;
        if !conv.success() {
            let conv_pem = run_cmd(
                "openssl",
                &["x509", "-inform", "PEM", "-in", &cer_s, "-out", &pem_s],
                None,
                Some(&env),
                true,
                false,
                None,
            )?;
            if !conv_pem.success() {
                return Err(ForgeError::new(format!(
                    "{} is not a valid DER or PEM X.509 certificate.",
                    cer_path.display()
                )));
            }
        }

        let cert_pub = run_cmd(
            "openssl",
            &["x509", "-in", &pem_s, "-pubkey", "-noout"],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
        let key_pub = run_cmd(
            "openssl",
            &["pkey", "-in", &key_s, "-pubout"],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
        if cert_pub.stdout.trim() != key_pub.stdout.trim() {
            return Err(ForgeError::new(format!(
                "{} was not issued for the private key at {}.",
                cer_path.display(),
                key_path.display()
            )));
        }

        let pass_arg = format!("pass:{password}");
        let p12_try = run_cmd(
            "openssl",
            &[
                "pkcs12",
                "-export",
                "-legacy",
                "-inkey",
                &key_s,
                "-in",
                &pem_s,
                "-name",
                friendly_name,
                "-passout",
                &pass_arg,
                "-out",
                &p12_s,
            ],
            None,
            Some(&env),
            true,
            false,
            None,
        )?;
        if !p12_try.success() {
            run_cmd(
                "openssl",
                &[
                    "pkcs12",
                    "-export",
                    "-inkey",
                    &key_s,
                    "-in",
                    &pem_s,
                    "-name",
                    friendly_name,
                    "-passout",
                    &pass_arg,
                    "-out",
                    &p12_s,
                ],
                None,
                Some(&env),
                true,
                true,
                None,
            )?;
        }
    } else {
        let conv = run_cmd(
            "certtool",
            &[
                "--certificate-info",
                "--inder",
                "--infile",
                &cer_s,
                "--no-text",
                "--outfile",
                &pem_s,
            ],
            None,
            Some(&env),
            true,
            false,
            None,
        )?;
        if !conv.success() {
            return Err(ForgeError::new(format!(
                "{} is not a valid DER certificate.",
                cer_path.display()
            )));
        }
        let cert_pub = run_cmd(
            "certtool",
            &["--pubkey-info", "--load-certificate", &pem_s],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
        let key_pub = run_cmd(
            "certtool",
            &["--pubkey-info", "--load-privkey", &key_s],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
        if cert_pub.stdout.trim() != key_pub.stdout.trim() {
            return Err(ForgeError::new(format!(
                "{} was not issued for the private key at {}.",
                cer_path.display(),
                key_path.display()
            )));
        }
        run_cmd(
            "certtool",
            &[
                "--to-p12",
                "--load-privkey",
                &key_s,
                "--load-certificate",
                &pem_s,
                "--p12-name",
                friendly_name,
                "--password",
                &password,
                "--pkcs-cipher",
                "3des-pkcs12",
                "--hash",
                "SHA1",
                "--outder",
                "--outfile",
                &p12_s,
            ],
            None,
            Some(&env),
            true,
            true,
            None,
        )?;
    }

    Ok((std::fs::read(&p12_path)?, password))
}

pub fn store_certificate(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    cer_path: &Path,
    repo: Option<&str>,
) -> Result<()> {
    if paths.find_tool("gh").is_none() {
        return Err(ForgeError::new(
            "GitHub CLI (`gh`) not found. Install it and run `gh auth login`.",
        ));
    }
    let key_path = signing_dir_for(cfg, paths).join("development.key");
    let friendly = if cfg.deploy.signing_cn.is_empty() {
        format!("{} CI", cfg.name)
    } else {
        cfg.deploy.signing_cn.clone()
    };
    let (p12_bytes, password) = build_p12_from_cer(cer_path, &key_path, paths, &friendly)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(p12_bytes);
    let env = paths.build_env();

    let mut args1 = vec!["secret", "set", "DEV_CERT_P12_BASE64"];
    let mut args2 = vec!["secret", "set", "DEV_CERT_PASSWORD"];
    if let Some(r) = repo {
        args1.extend(["--repo", r]);
        args2.extend(["--repo", r]);
    }
    run_cmd(
        "gh",
        &args1,
        Some(&cfg.root),
        Some(&env),
        true,
        true,
        Some(&b64),
    )?;
    run_cmd(
        "gh",
        &args2,
        Some(&cfg.root),
        Some(&env),
        true,
        true,
        Some(&password),
    )?;
    ok("Uploaded DEV_CERT_P12_BASE64 and DEV_CERT_PASSWORD to GitHub repository secrets.");
    Ok(())
}

pub fn store_asc_credentials(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    key_id: &str,
    issuer_id: &str,
    p8_path: &Path,
    repo: Option<&str>,
) -> Result<()> {
    if paths.find_tool("gh").is_none() {
        return Err(ForgeError::new(
            "GitHub CLI (`gh`) not found. Install it and run `gh auth login`.",
        ));
    }
    if !p8_path.is_file() {
        return Err(ForgeError::new(format!(
            "App Store Connect .p8 file not found: {}",
            p8_path.display()
        )));
    }

    let env = paths.build_env();
    if paths.find_tool("openssl").is_some() {
        let p8_s = p8_path.to_string_lossy().to_string();
        let chk = run_cmd(
            "openssl",
            &["pkey", "-in", &p8_s, "-noout"],
            None,
            Some(&env),
            true,
            false,
            None,
        )?;
        if !chk.success() {
            return Err(ForgeError::new(format!(
                "{} does not appear to be a valid private key (.p8).",
                p8_path.display()
            )));
        }
    }

    let p8_content = std::fs::read_to_string(p8_path)?;
    for (name, val) in [
        ("ASC_KEY_ID", key_id.trim()),
        ("ASC_ISSUER_ID", issuer_id.trim()),
        ("ASC_PRIVATE_KEY", p8_content.as_str()),
    ] {
        let mut args = vec!["secret", "set", name];
        if let Some(r) = repo {
            args.extend(["--repo", r]);
        }
        run_cmd(
            "gh",
            &args,
            Some(&cfg.root),
            Some(&env),
            true,
            true,
            Some(val),
        )?;
    }
    ok("Uploaded ASC_KEY_ID, ASC_ISSUER_ID, and ASC_PRIVATE_KEY to GitHub repository secrets.");
    Ok(())
}

pub fn get_signing_status(
    cfg: &ProjectConfig,
    paths: &ForgePaths,
    repo: Option<&str>,
) -> SigningStatus {
    let sdir = signing_dir_for(cfg, paths);
    let key_path = sdir.join("development.key");
    let csr_path = sdir.join("development.certSigningRequest");

    let gh = paths.find_tool("gh");
    let mut present = std::collections::HashSet::new();
    let mut gh_connected = false;
    let mut gh_error = String::new();

    if let Some(ref gh_path) = gh {
        let gh_s = gh_path.to_string_lossy().to_string();
        let mut args = vec!["secret", "list", "--json", "name", "--jq", ".[].name"];
        if let Some(r) = repo {
            args.extend(["--repo", r]);
        }
        if let Ok(out) = run_cmd(
            &gh_s,
            &args,
            Some(&cfg.root),
            Some(&paths.build_env()),
            true,
            false,
            None,
        ) {
            if out.success() {
                gh_connected = true;
                for ln in out.stdout.lines() {
                    let t = ln.trim();
                    if !t.is_empty() {
                        present.insert(t.to_string());
                    }
                }
            } else {
                gh_error = out
                    .stderr
                    .lines()
                    .last()
                    .or_else(|| out.stdout.lines().last())
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
        }
    }

    let secrets = REQUIRED_SECRETS
        .iter()
        .map(|s| SecretState {
            name: (*s).to_string(),
            ready: present.contains(*s),
        })
        .collect();

    SigningStatus {
        local_key: key_path.is_file(),
        local_key_path: key_path.to_string_lossy().to_string(),
        csr_exists: csr_path.is_file(),
        csr_path: csr_path.to_string_lossy().to_string(),
        gh_available: gh.is_some(),
        gh_repo_connected: gh_connected,
        gh_error,
        secrets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_build_p12_roundtrip_and_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = ForgePaths {
            home: tmp.path().join("home"),
            state: tmp.path().join("state"),
            signing_dir: tmp.path().join("signing"),
        };
        if paths.find_tool("openssl").is_none() {
            return;
        }
        let mut cfg = crate::config::detect_project_config(&tmp.path().join("repo"));
        cfg.name = "SignDemo".into();

        let (key_path, csr_path) = request_certificate(&cfg, &paths, Some("SignDemo CI")).unwrap();
        assert!(key_path.is_file());
        assert!(csr_path.is_file());

        // Refuses to overwrite existing key
        assert!(request_certificate(&cfg, &paths, None).is_err());

        // Issue a self-signed DER cert matching CSR/key
        let cer_path = tmp.path().join("development.cer");
        run_cmd(
            "openssl",
            &[
                "x509",
                "-req",
                "-in",
                &csr_path.to_string_lossy(),
                "-signkey",
                &key_path.to_string_lossy(),
                "-days",
                "30",
                "-outform",
                "DER",
                "-out",
                &cer_path.to_string_lossy(),
            ],
            None,
            None,
            true,
            true,
            None,
        )
        .unwrap();

        let (p12, pw) = build_p12_from_cer(&cer_path, &key_path, &paths, "SignDemo CI").unwrap();
        assert!(p12.len() > 100);
        assert!(pw.len() >= 16);

        // Unrelated key/cert rejected
        let other_key = tmp.path().join("other.key");
        let other_cer = tmp.path().join("other.cer");
        run_cmd(
            "openssl",
            &["genrsa", "-out", &other_key.to_string_lossy(), "2048"],
            None,
            None,
            true,
            true,
            None,
        )
        .unwrap();
        run_cmd(
            "openssl",
            &[
                "req",
                "-new",
                "-x509",
                "-key",
                &other_key.to_string_lossy(),
                "-subj",
                "/CN=Other",
                "-days",
                "1",
                "-outform",
                "DER",
                "-out",
                &other_cer.to_string_lossy(),
            ],
            None,
            None,
            true,
            true,
            None,
        )
        .unwrap();
        assert!(build_p12_from_cer(&other_cer, &key_path, &paths, "SignDemo CI").is_err());
    }
}
