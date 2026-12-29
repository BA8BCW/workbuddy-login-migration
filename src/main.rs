// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use clap::{Parser, Subcommand};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const AUTH_REL: &str = "auth/workbuddy-desktop.info";
const LOGOUT_SUFFIX: &str = ".logged-out";
const PROTECTED_PROCESSES: &[&str] = &[
    "WorkBuddy.exe",
    "WorkBuddy-app.exe",
    "WorkBuddyUpdateService.exe",
    "WorkBuddy AI.exe",
    "workbuddy-editor-sdk-supervisor.exe",
];

#[derive(Parser, Debug)]
#[command(name = "workbuddy-migrate", version, about = "WorkBuddy login credential migration tool")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Export login credential from this PC into a backup folder
    Export(ExportArgs),
    /// Install a backup into a WorkBuddy config directory
    Install(InstallArgs),
    /// Restore the previous auth file from its .bak backup
    Restore(RestoreArgs),
    /// Verify backup structure and optionally validate token expiry
    Verify(VerifyArgs),
    /// Decrypt encrypted auth fields and write readable JSON
    Decrypt(DecryptArgs),
}

#[derive(Parser, Debug)]
struct ExportArgs {
    /// Source WorkBuddy config directory
    #[arg(long)]
    config_dir: Option<PathBuf>,
    /// Backup output directory
    #[arg(long, default_value = "workbuddy-login-backup")]
    out: PathBuf,
}

#[derive(Parser, Debug)]
struct InstallArgs {
    /// Backup directory or auth file path
    #[arg(default_value = "workbuddy-login-backup")]
    backup: PathBuf,
    /// Target config directory, overrides --kind
    #[arg(long)]
    target_dir: Option<PathBuf>,
    /// Target kind: workbuddy, workbuddy-ai or custom
    #[arg(long, default_value = "workbuddy")]
    kind: String,
    /// Do not start WorkBuddy after install
    #[arg(long)]
    no_launch: bool,
}

#[derive(Parser, Debug)]
struct RestoreArgs {
    /// Target config directory
    #[arg(long)]
    target_dir: Option<PathBuf>,
    /// Target kind: workbuddy or workbuddy-ai
    #[arg(long, default_value = "workbuddy")]
    kind: String,
    /// Start WorkBuddy after restore
    #[arg(long)]
    launch: bool,
}

#[derive(Parser, Debug)]
struct VerifyArgs {
    /// Backup directory or auth file path
    #[arg(default_value = "workbuddy-login-backup")]
    path: PathBuf,
    /// Base64 at-rest secret key; defaults to WORKBUDDY_AT_REST_KEY
    #[arg(long)]
    key: Option<String>,
}

#[derive(Parser, Debug)]
struct DecryptArgs {
    /// Backup directory or auth file path
    #[arg(default_value = "workbuddy-login-backup")]
    path: PathBuf,
    /// Base64 at-rest secret key; defaults to WORKBUDDY_AT_REST_KEY
    #[arg(long)]
    key: Option<String>,
    /// Write decrypted JSON to this file instead of stdout
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    suite: u32,
    key_id: String,
    nonce: String,
    auth_tag: String,
    ciphertext: String,
}

#[derive(Debug, Default)]
struct BackupMeta {
    key_id: Option<String>,
    field_count: usize,
    uid: Option<String>,
    expires_at_ms: Option<u64>,
    refresh_expires_at_ms: Option<u64>,
}

fn main() {
    let cli = Cli::parse();
    if let Err(err) = run(cli) {
        let msg = format!("{err:#}");
        let _ = log_line(&format!("ERROR: {msg}"));
        eprintln!("[ERROR] {msg}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Commands::Export(args) => cmd_export(args),
        Commands::Install(args) => cmd_install(args),
        Commands::Restore(args) => cmd_restore(args),
        Commands::Verify(args) => cmd_verify(args),
        Commands::Decrypt(args) => cmd_decrypt(args),
    }
}

fn cmd_export(args: ExportArgs) -> Result<()> {
    let src_dir = args.config_dir.unwrap_or_else(|| default_config_dir("workbuddy"));
    let src_auth = src_dir.join(AUTH_REL);
    if !src_auth.is_file() {
        bail!(
            "source auth file not found: {}\nMake sure WorkBuddy is logged in on this PC.",
            src_auth.display()
        );
    }

    let out_auth = args.out.join(AUTH_REL);
    if let Some(parent) = out_auth.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::copy(&src_auth, &out_auth)
        .with_context(|| format!("failed to copy {} to {}", src_auth.display(), out_auth.display()))?;

    let src_keyblob = src_dir.join("keyblob");
    if src_keyblob.is_file() {
        fs::copy(&src_keyblob, args.out.join("keyblob"))
            .with_context(|| "failed to copy keyblob")?;
    }

    log_line(&format!("exported {} -> {}", src_auth.display(), out_auth.display()))?;
    println!("[OK] Exported login credential to: {}", args.out.display());
    println!("     Auth file: {}", out_auth.display());
    Ok(())
}

fn cmd_install(args: InstallArgs) -> Result<()> {
    let backup_auth = resolve_auth_path(&args.backup)?;
    let backup_value = read_json(&backup_auth)?;
    let meta = inspect_auth(&backup_value)?;
    println!(
        "[OK] Backup verified: fields={}, keyId={}",
        meta.field_count,
        meta.key_id.as_deref().unwrap_or("?")
    );

    let target_dir = args
        .target_dir
        .unwrap_or_else(|| default_config_dir(&args.kind));
    let target_auth = target_dir.join(AUTH_REL);

    println!("Target config dir: {}", target_dir.display());
    println!("[1/5] Stopping WorkBuddy processes...");
    kill_workbuddy_processes();

    println!("[2/5] Backing up existing target login file...");
    if let Some(parent) = target_auth.parent() {
        fs::create_dir_all(parent)?;
    }
    if target_auth.is_file() {
        let bak = with_suffix(&target_auth, ".bak");
        fs::copy(&target_auth, &bak)
            .with_context(|| format!("failed to back up {}", target_auth.display()))?;
        println!("      Backup saved as: {}", bak.display());
    } else {
        println!("      No existing login file, skip backup.");
    }

    println!("[3/5] Writing new login credential...");
    fs::copy(&backup_auth, &target_auth)
        .with_context(|| format!("failed to write {}", target_auth.display()))?;

    println!("[4/5] Removing logout marker...");
    let logout = format!("{}{}", target_auth.display(), LOGOUT_SUFFIX);
    let _ = fs::remove_file(logout);

    println!("[5/5] Starting WorkBuddy...");
    if args.no_launch {
        println!("      Launch skipped (--no-launch).");
    } else if !launch_for_kind(&args.kind) {
        println!("      Program not found automatically. Start target WorkBuddy manually.");
    }

    log_line(&format!(
        "installed {} -> {}",
        backup_auth.display(),
        target_auth.display()
    ))?;
    println!("[OK] Login credential installed: {}", target_auth.display());
    Ok(())
}

fn cmd_restore(args: RestoreArgs) -> Result<()> {
    let target_dir = args.target_dir.unwrap_or_else(|| default_config_dir(&args.kind));
    let target_auth = target_dir.join(AUTH_REL);
    let bak = with_suffix(&target_auth, ".bak");
    if !bak.is_file() {
        bail!("backup file not found: {}", bak.display());
    }
    kill_workbuddy_processes();
    fs::copy(&bak, &target_auth)
        .with_context(|| format!("failed to restore {}", target_auth.display()))?;
    let logout = format!("{}{}", target_auth.display(), LOGOUT_SUFFIX);
    let _ = fs::remove_file(logout);
    log_line(&format!("restored {} -> {}", bak.display(), target_auth.display()))?;
    println!("[OK] Restored previous login file from: {}", bak.display());
    if args.launch {
        launch_for_kind(&args.kind);
    }
    Ok(())
}

fn cmd_verify(args: VerifyArgs) -> Result<()> {
    let auth_path = resolve_auth_path(&args.path)?;
    let value = read_json(&auth_path)?;
    let meta = inspect_auth(&value)?;
    println!("[OK] Structure valid: {}", auth_path.display());
    println!("     Encrypted fields: {}", meta.field_count);
    println!("     Envelope keyId: {}", meta.key_id.as_deref().unwrap_or("?"));
    if let Some(uid) = &meta.uid {
        println!("     Account uid: {uid}");
    }

    let now = now_ms();
    if let Some(exp) = meta.expires_at_ms {
        let status = if u128::from(exp) > now { "not expired" } else { "EXPIRED" };
        println!("     Access expiry (metadata): {} ms ({status})", exp);
    }
    if let Some(exp) = meta.refresh_expires_at_ms {
        let status = if u128::from(exp) > now { "not expired" } else { "EXPIRED" };
        println!("     Refresh expiry (metadata): {} ms ({status})", exp);
    }

    if let Some(key_arg) = args.key.or_else(env_key) {
        let (key, kid) = parse_at_rest_key(&key_arg)?;
        if meta.key_id.as_deref() != Some(kid.as_str()) {
            bail!(
                "key mismatch: backup keyId={}, provided key keyId={}",
                meta.key_id.as_deref().unwrap_or("?"),
                kid
            );
        }
        let mut decrypted = value.clone();
        decrypt_value(&mut decrypted, &key, &kid)?;
        println!("[OK] Decryption succeeded with provided key.");

        if let Some(uid) = decrypted.pointer("/account/uid").and_then(Value::as_str) {
            println!("     Decrypted uid: {uid}");
        }
        if let Some(nickname) = decrypted.pointer("/account/nickname").and_then(Value::as_str) {
            println!("     Nickname: {nickname}");
        }
        if let Some(phone) = decrypted.pointer("/account/phoneNumber").and_then(Value::as_str) {
            println!("     Phone: {phone}");
        }
        for field in ["accessToken", "refreshToken"] {
            if let Some(tok) = decrypted
                .pointer(&format!("/auth/{field}"))
                .and_then(Value::as_str)
            {
                report_jwt(field, tok, now);
            }
        }
    } else {
        println!("     Tip: set WORKBUDDY_AT_REST_KEY or pass --key to verify token expiry.");
    }
    Ok(())
}

fn cmd_decrypt(args: DecryptArgs) -> Result<()> {
    let auth_path = resolve_auth_path(&args.path)?;
    let mut value = read_json(&auth_path)?;
    let key_arg = args
        .key
        .or_else(env_key)
        .context("missing key: pass --key <base64> or set WORKBUDDY_AT_REST_KEY")?;
    let (key, kid) = parse_at_rest_key(&key_arg)?;
    decrypt_value(&mut value, &key, &kid)?;

    let text = serde_json::to_string_pretty(&value)?;
    if let Some(out) = args.out {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(&out, &text)?;
        log_line(&format!("decrypted {} -> {}", auth_path.display(), out.display()))?;
        println!("[OK] Decrypted JSON written to: {}", out.display());
        println!("[WARN] The output contains plaintext login tokens. Keep it private.");
    } else {
        eprintln!("[WARN] Output contains plaintext login tokens. Keep it private.");
        println!("{text}");
    }
    Ok(())
}

fn env_key() -> Option<String> {
    env::var("WORKBUDDY_AT_REST_KEY").ok().filter(|s| !s.trim().is_empty())
}

fn default_config_dir(kind: &str) -> PathBuf {
    let home = home_dir();
    match kind.to_ascii_lowercase().as_str() {
        "workbuddy-ai" | "ai" => home.join(".workbuddy-ai"),
        _ => home.join(".workbuddy"),
    }
}

fn home_dir() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_auth_path(path: &Path) -> Result<PathBuf> {
    let candidates = if path.is_dir() {
        vec![path.join(AUTH_REL), path.join("workbuddy-desktop.info")]
    } else {
        vec![path.to_path_buf()]
    };
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    bail!("auth file not found under: {}", path.display())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn read_json(path: &Path) -> Result<Value> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {}", path.display()))
}

fn parse_envelope(text: &str) -> Result<Envelope> {
    let bytes = STANDARD
        .decode(text)
        .context("envelope is not valid base64")?;
    let env: Envelope = serde_json::from_slice(&bytes).context("envelope is not valid JSON")?;
    if env.suite != 1 {
        bail!("unsupported envelope suite: {}", env.suite);
    }
    if env.key_id.len() != 16 || !env.key_id.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("invalid envelope keyId: {}", env.key_id);
    }
    let nonce = STANDARD.decode(&env.nonce).context("invalid nonce base64")?;
    if nonce.len() != 12 {
        bail!("invalid nonce length: {}", nonce.len());
    }
    let tag = STANDARD.decode(&env.auth_tag).context("invalid authTag base64")?;
    if tag.len() != 16 {
        bail!("invalid authTag length: {}", tag.len());
    }
    let ct = STANDARD
        .decode(&env.ciphertext)
        .context("invalid ciphertext base64")?;
    if ct.is_empty() {
        bail!("empty ciphertext");
    }
    Ok(env)
}

fn inspect_auth(value: &Value) -> Result<BackupMeta> {
    let mut meta = BackupMeta {
        uid: value
            .pointer("/account/uid")
            .and_then(Value::as_str)
            .map(str::to_string),
        expires_at_ms: value.pointer("/auth/expiresAt").and_then(Value::as_u64),
        refresh_expires_at_ms: value
            .pointer("/auth/refreshExpiresAt")
            .and_then(Value::as_u64),
        ..Default::default()
    };
    let mut envs = Vec::new();
    collect_envelopes(value, &mut envs)?;
    if envs.is_empty() {
        bail!("no encrypted fields found in auth file");
    }
    for env in &envs {
        if let Some(kid) = &meta.key_id {
            if kid != &env.key_id {
                bail!("mixed envelope keyIds: {kid} vs {}", env.key_id);
            }
        } else {
            meta.key_id = Some(env.key_id.clone());
        }
    }
    for required in ["/auth/accessToken", "/auth/refreshToken"] {
        let node = value
            .pointer(required)
            .with_context(|| format!("missing required field {required}"))?;
        if node.get("$wbEncrypted").and_then(Value::as_u64) != Some(1)
            || node.get("envelope").and_then(Value::as_str).is_none()
        {
            bail!("field {required} is not an encrypted envelope");
        }
    }
    meta.field_count = envs.len();
    Ok(meta)
}

fn collect_envelopes(value: &Value, out: &mut Vec<Envelope>) -> Result<()> {
    match value {
        Value::Object(map) => {
            if map.get("$wbEncrypted").and_then(Value::as_u64) == Some(1) {
                let s = map
                    .get("envelope")
                    .and_then(Value::as_str)
                    .context("encrypted field missing envelope string")?;
                out.push(parse_envelope(s)?);
                return Ok(());
            }
            for child in map.values() {
                collect_envelopes(child, out)?;
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_envelopes(child, out)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn decrypt_value(value: &mut Value, key: &[u8; 32], expected_kid: &str) -> Result<()> {
    let envelope_text = match value {
        Value::Object(map) if map.get("$wbEncrypted").and_then(Value::as_u64) == Some(1) => Some(
            map.get("envelope")
                .and_then(Value::as_str)
                .context("encrypted field missing envelope string")?
                .to_string(),
        ),
        _ => None,
    };
    if let Some(env_text) = envelope_text {
        let env = parse_envelope(&env_text)?;
        if env.key_id != expected_kid {
            bail!(
                "keyId mismatch: expected {expected_kid}, envelope {}",
                env.key_id
            );
        }
        let pt = decrypt_envelope(&env, key)?;
        let text = String::from_utf8(pt).context("decrypted field is not UTF-8")?;
        *value = Value::String(text);
        return Ok(());
    }
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                decrypt_value(child, key, expected_kid)?;
            }
        }
        Value::Array(items) => {
            for child in items.iter_mut() {
                decrypt_value(child, key, expected_kid)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn decrypt_envelope(env: &Envelope, key: &[u8; 32]) -> Result<Vec<u8>> {
    let nonce_vec = STANDARD.decode(&env.nonce)?;
    let tag = STANDARD.decode(&env.auth_tag)?;
    let mut ciphertext = STANDARD.decode(&env.ciphertext)?;
    ciphertext.extend_from_slice(&tag);
    let aad = build_aad(&env.key_id, env.suite, false);
    let cipher = Aes256Gcm::new_from_slice(key).context("invalid AES key length")?;
    let nonce = Nonce::from_slice(&nonce_vec);
    cipher
        .decrypt(nonce, Payload { msg: &ciphertext, aad: &aad })
        .map_err(|_| anyhow::anyhow!("ciphertext authentication failed"))
}

fn parse_at_rest_key(raw: &str) -> Result<([u8; 32], String)> {
    let raw = raw.trim();
    let decoded = STANDARD
        .decode(raw)
        .context("at-rest key is not valid base64")?;
    if decoded.len() != 32 {
        bail!("at-rest key must decode to 32 bytes, got {}", decoded.len());
    }
    let protector: [u8; 32] = Sha256::digest(raw.as_bytes()).into();
    let kid = derive_key_id(&protector);
    Ok((protector, kid))
}

fn derive_key_id(key: &[u8]) -> String {
    let digest = Sha256::digest(key);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..16].to_string()
}

fn build_aad(key_id: &str, suite: u32, file: bool) -> Vec<u8> {
    let (tag, framing) = if file { ("WBEF1", 1u8) } else { ("WBEV1", 2u8) };
    let mut out = Vec::new();
    out.extend_from_slice(b"WB-AAD\0");
    out.push(1);
    out.extend_from_slice(&length_prefixed(tag));
    out.extend_from_slice(&length_prefixed("sym-v1"));
    out.extend_from_slice(&suite.to_be_bytes());
    out.extend_from_slice(&length_prefixed(key_id));
    out.push(framing);
    out.push(0); // no sequence
    out.push(0); // final not set
    out
}

fn length_prefixed(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(4 + bytes.len());
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
    out
}

fn report_jwt(label: &str, token: &str, now_ms: u128) {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() < 2 {
        println!("     {label}: not a JWT");
        return;
    }
    let payload = match URL_SAFE_NO_PAD.decode(parts[1]) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => v,
            Err(err) => {
                println!("     {label}: JWT payload invalid JSON: {err}");
                return;
            }
        },
        Err(err) => {
            println!("     {label}: JWT payload decode failed: {err}");
            return;
        }
    };
    let exp = payload.get("exp").and_then(Value::as_u64);
    let now_s = (now_ms / 1000) as u64;
    let status = match exp {
        Some(e) if e > now_s => format!("VALID (expires in {}s)", e - now_s),
        Some(e) => format!("EXPIRED ({}s ago)", now_s.saturating_sub(e)),
        None => "VALID (no exp)".to_string(),
    };
    println!("     {label}: {status}");
    for field in ["typ", "login_method", "nickname", "sub"] {
        if let Some(v) = payload.get(field) {
            let text = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            println!("       {field}: {text}");
        }
    }
}

fn kill_workbuddy_processes() {
    #[cfg(windows)]
    {
        for proc_name in PROTECTED_PROCESSES {
            let _ = Command::new("taskkill")
                .args(["/F", "/IM", proc_name])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

fn launch_for_kind(kind: &str) -> bool {
    #[cfg(windows)]
    {
        let Ok(local) = env::var("LOCALAPPDATA") else {
            return false;
        };
        let base = PathBuf::from(local).join("Programs");
        let exe = match kind.to_ascii_lowercase().as_str() {
            "workbuddy-ai" | "ai" => base.join("WorkBuddy AI").join("WorkBuddy AI.exe"),
            "custom" => return false,
            _ => base.join("WorkBuddy").join("WorkBuddy.exe"),
        };
        if exe.is_file() && Command::new(&exe).spawn().is_ok() {
            return true;
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = kind;
        false
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn log_path() -> PathBuf {
    if let Ok(p) = env::var("WORKBUDDY_MIGRATE_LOG") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    env::temp_dir().join("workbuddy-migrate.log")
}

fn log_line(line: &str) -> Result<()> {
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to open log file {}", path.display()))?;
    writeln!(file, "[{}] {}", now_ms(), line)?;
    Ok(())
}

#[allow(dead_code)]
fn _status_json(meta: &BackupMeta) -> Value {
    json!({
        "keyId": meta.key_id,
        "fields": meta.field_count,
        "uid": meta.uid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_id_is_derived_from_protector_key() {
        let raw = "Sik9U5aXhCdwTVEwsEySDOmDoB9r9ntFxHF1fst9LQI=";
        let (_, kid) = parse_at_rest_key(raw).unwrap();
        assert_eq!(kid, "9127dea1b44020a7");
    }

    #[test]
    fn aad_shape_is_stable() {
        let aad = build_aad("9127dea1b44020a7", 1, false);
        assert!(aad.starts_with(b"WB-AAD\0\x01"));
        assert!(aad.ends_with(&[2, 0, 0]));
    }
}
