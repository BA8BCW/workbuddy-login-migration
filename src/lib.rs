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
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const AUTH_REL: &str = "auth/workbuddy-desktop.info";
pub const LOGOUT_SUFFIX: &str = ".logged-out";
pub const PROTECTED_PROCESSES: &[&str] = &[
    "WorkBuddy.exe",
    "WorkBuddy-app.exe",
    "WorkBuddyUpdateService.exe",
    "WorkBuddy AI.exe",
    "workbuddy-editor-sdk-supervisor.exe",
];

// ============================================================
// Credential envelope / crypto
// ============================================================

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub suite: u32,
    pub key_id: String,
    pub nonce: String,
    pub auth_tag: String,
    pub ciphertext: String,
}

#[derive(Debug, Default, Clone)]
pub struct BackupMeta {
    pub key_id: Option<String>,
    pub field_count: usize,
    pub uid: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub refresh_expires_at_ms: Option<u64>,
}

pub fn parse_envelope(text: &str) -> Result<Envelope> {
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
    let tag = STANDARD
        .decode(&env.auth_tag)
        .context("invalid authTag base64")?;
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

pub fn collect_envelopes(value: &Value, out: &mut Vec<Envelope>) -> Result<()> {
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

pub fn inspect_auth(value: &Value) -> Result<BackupMeta> {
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

pub fn decrypt_value(value: &mut Value, key: &[u8; 32], expected_kid: &str) -> Result<()> {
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

pub fn decrypt_envelope(env: &Envelope, key: &[u8; 32]) -> Result<Vec<u8>> {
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

pub fn parse_at_rest_key(raw: &str) -> Result<([u8; 32], String)> {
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

pub fn derive_key_id(key: &[u8]) -> String {
    let digest = Sha256::digest(key);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex[..16].to_string()
}

pub fn build_aad(key_id: &str, suite: u32, file: bool) -> Vec<u8> {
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

// ============================================================
// Basic path / file helpers
// ============================================================

pub fn default_config_dir(kind: &str) -> PathBuf {
    let home = home_dir();
    match kind.to_ascii_lowercase().as_str() {
        "workbuddy-ai" | "ai" => home.join(".workbuddy-ai"),
        _ => home.join(".workbuddy"),
    }
}

pub fn home_dir() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn resolve_auth_path(path: &Path) -> Result<PathBuf> {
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

pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

pub fn read_json(path: &Path) -> Result<Value> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {}", path.display()))
}

pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

pub fn log_path() -> PathBuf {
    if let Ok(p) = env::var("WORKBUDDY_MIGRATE_LOG") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    env::temp_dir().join("workbuddy-migrate.log")
}

pub fn log_line(line: &str) -> Result<()> {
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

pub fn env_key() -> Option<String> {
    env::var("WORKBUDDY_AT_REST_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
}

use std::process::Stdio;

pub fn export_credential(src_dir: &Path, out_dir: &Path) -> Result<PathBuf> {
    let src_auth = src_dir.join(AUTH_REL);
    if !src_auth.is_file() {
        bail!(
            "source auth file not found: {}\nMake sure WorkBuddy is logged in on this PC.",
            src_auth.display()
        );
    }
    let out_auth = out_dir.join(AUTH_REL);
    if let Some(parent) = out_auth.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::copy(&src_auth, &out_auth)
        .with_context(|| format!("failed to copy {} to {}", src_auth.display(), out_auth.display()))?;
    let src_keyblob = src_dir.join("keyblob");
    if src_keyblob.is_file() {
        fs::copy(&src_keyblob, out_dir.join("keyblob"))
            .with_context(|| "failed to copy keyblob")?;
    }
    log_line(&format!("exported {} -> {}", src_auth.display(), out_auth.display()))?;
    Ok(out_auth)
}
pub fn is_known_key_id(kid: &str) -> bool {
    // Current known production keyId. Future WorkBuddy versions may rotate this.
    kid == "9127dea1b44020a7"
}

pub fn discover_workbuddy_exe(kind: &str) -> Option<PathBuf> {
    let kind = kind.to_ascii_lowercase();
    let is_ai = kind == "workbuddy-ai" || kind == "ai";
    if kind == "custom" {
        return None;
    }
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    let programs = local.join("Programs");
    let mut candidates: Vec<PathBuf> = if is_ai {
        vec![
            programs.join("WorkBuddy AI").join("WorkBuddy AI.exe"),
            programs.join("WorkBuddyAI").join("WorkBuddy AI.exe"),
            programs.join("WorkBuddyAI").join("WorkBuddyAI.exe"),
            programs.join("WorkBuddy").join("WorkBuddy.exe"),
        ]
    } else {
        vec![
            programs.join("WorkBuddy").join("WorkBuddy.exe"),
            programs.join("WorkBuddyAI").join("WorkBuddy.exe"),
            programs.join("WorkBuddy").join("WorkBuddy-app.exe"),
        ]
    };
    for p in &programs.clone() {
        let _ = p;
    }

    // Registry uninstall entries (HKCU / HKLM) may report the real install location.
    #[cfg(windows)]
    {
        for root in [
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            "HKLM\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        ] {
            let output = Command::new("reg")
                .args(["query", root, "/s", "/f", "WorkBuddy"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .output();
            if let Ok(out) = output {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let line = line.trim();
                    if let Some((_, value)) = line.split_once("REG_SZ") {
                        let value = value.trim().trim_matches('"');
                        if let Some(exe) = value.strip_suffix(",0") {
                            let p = PathBuf::from(exe);
                            if p.is_file() {
                                candidates.insert(0, p);
                            }
                        }
                    }
                }
            }
        }
    }

    candidates.into_iter().find(|p| p.is_file())
}

pub fn file_version(exe: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        let script = format!(
            "(Get-Item -LiteralPath '{}').VersionInfo.ProductVersion",
            exe.display().to_string().replace('\'', "''")
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = exe;
        None
    }
}

pub fn running_workbuddy_processes() -> Vec<&'static str> {
    let mut running = Vec::new();
    #[cfg(windows)]
    {
        for proc_name in PROTECTED_PROCESSES {
            let out = Command::new("tasklist")
                .args(["/FI", &format!("IMAGENAME eq {proc_name}"), "/NH"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .output();
            if let Ok(out) = out {
                let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
                if text.contains(&proc_name.to_ascii_lowercase()) {
                    running.push(*proc_name);
                }
            }
        }
    }
    running
}

pub fn kill_workbuddy_processes() {
    #[cfg(windows)]
    {
        for proc_name in PROTECTED_PROCESSES {
            let _ = Command::new("taskkill")
                .args(["/F", "/IM", proc_name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        // Wait until the processes have actually exited so the file is no longer locked.
        for _ in 0..20 {
            if running_workbuddy_processes().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

pub fn launch_for_kind(kind: &str) -> bool {
    #[cfg(windows)]
    {
        if let Some(exe) = discover_workbuddy_exe(kind) {
            if Command::new(&exe).spawn().is_ok() {
                return true;
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = kind;
        false
    }
}

/// Backup file path for the previous login, including a timestamped history copy.
pub fn backup_timestamped(target_auth: &Path) -> Result<PathBuf> {
    let stamp = accounts::format_timestamp(now_ms() as u64);
    let mut p = target_auth.as_os_str().to_os_string();
    p.push(format!(".bak.{stamp}"));
    Ok(PathBuf::from(p))
}

/// List all available backups for a target, newest first: (`path`, `is_legacy_bak`).
pub fn list_backups(target_dir: &Path) -> Vec<PathBuf> {
    let target_auth = target_dir.join(AUTH_REL);
    let legacy = with_suffix(&target_auth, ".bak");
    let mut out = Vec::new();
    if legacy.is_file() {
        out.push(legacy);
    }
    let parent = target_auth.parent();
    let Some(parent) = parent else { return out };
    let prefix = format!(
        "{}.bak.",
        target_auth
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    );
    let mut history: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&prefix) {
                let path = entry.path();
                let modified = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                history.push((modified, path));
            }
        }
    }
    history.sort_by(|a, b| b.0.cmp(&a.0));
    out.extend(history.into_iter().map(|(_, p)| p));
    out
}

/// Copy an existing target auth file into both `.bak` (legacy) and a timestamped history file.
/// Returns the timestamped backup path if a backup was created.
fn backup_target(target_auth: &Path, log: &mut impl FnMut(&str)) -> Result<Option<PathBuf>> {
    if !target_auth.is_file() {
        return Ok(None);
    }
    let legacy = with_suffix(target_auth, ".bak");
    fs::copy(target_auth, &legacy)
        .with_context(|| format!("failed to back up {}", target_auth.display()))?;
    let mut history_path = backup_timestamped(target_auth)?;
    let mut n = 1;
    while history_path.exists() {
        let mut s = history_path.as_os_str().to_os_string();
        s.push(format!("-{n}"));
        history_path = PathBuf::from(s);
        n += 1;
    }
    fs::copy(target_auth, &history_path)
        .with_context(|| format!("failed to back up history {}", history_path.display()))?;
    log(&format!("      Backup saved as: {}", legacy.display()));
    log(&format!("      History copy: {}", history_path.display()));
    // Prune old history beyond 10 entries.
    let keep = 10usize;
    let all = list_backups(target_auth.parent().and_then(|p| p.parent()).unwrap_or(Path::new(".")));
    let historical: Vec<PathBuf> = all
        .into_iter()
        .filter(|p| p != &legacy)
        .collect();
    for old in historical.into_iter().skip(keep) {
        let _ = fs::remove_file(old);
    }
    Ok(Some(history_path))
}

pub fn install_credential(
    backup_path: &Path,
    target_dir: &Path,
    kind: &str,
    no_launch: bool,
    mut log: impl FnMut(&str),
) -> Result<PathBuf> {
    let backup_auth = resolve_auth_path(backup_path)?;
    let backup_bytes = fs::read(&backup_auth)
        .with_context(|| format!("failed to read {}", backup_auth.display()))?;
    let backup_value: Value =
        serde_json::from_slice(&backup_bytes).context("backup auth file is not valid JSON")?;
    let meta = inspect_auth(&backup_value)?;
    log(&format!(
        "[OK] Backup verified: fields={}, keyId={}",
        meta.field_count,
        meta.key_id.as_deref().unwrap_or("?")
    ));
    if let Some(kid) = meta.key_id.as_deref() {
        if !is_known_key_id(kid) {
            log(&format!(
                "[WARN] Unknown envelope keyId {kid}; WorkBuddy may not accept this credential."
            ));
        }
    }

    let target_auth = target_dir.join(AUTH_REL);
    log(&format!("Target config dir: {}", target_dir.display()));
    if let Some(exe) = discover_workbuddy_exe(kind) {
        let version = file_version(&exe).unwrap_or_else(|| "?".to_string());
        log(&format!(
            "      Detected client: {} (version {version})",
            exe.display()
        ));
    } else if kind != "custom" {
        log("      Client executable not found automatically.");
    }
    let running = running_workbuddy_processes();
    if !running.is_empty() {
        log(&format!(
            "[1/5] Stopping WorkBuddy processes: {}",
            running.join(", ")
        ));
    } else {
        log("[1/5] No running WorkBuddy processes.");
    }
    kill_workbuddy_processes();
    let still = running_workbuddy_processes();
    if !still.is_empty() {
        bail!("无法结束进程 {}，请手动退出 WorkBuddy 后重试", still.join(", "));
    }

    log("[2/5] Backing up existing target login file...");
    if let Some(parent) = target_auth.parent() {
        fs::create_dir_all(parent)?;
    }
    let previous_bytes = if target_auth.is_file() {
        fs::read(&target_auth).ok()
    } else {
        None
    };
    let history = backup_target(&target_auth, &mut log)?;
    if history.is_none() {
        log("      No existing login file, skip backup.");
    }

    log("[3/5] Writing new login credential (atomic)...");
    if let Err(err) = accounts::write_file_atomic(&target_auth, &backup_bytes, 10) {
        // Roll back to the previous content on failure.
        if let Some(prev) = previous_bytes {
            let _ = accounts::write_file_atomic(&target_auth, &prev, 5);
            log("      Rolled back to previous login file after write failure.");
        }
        return Err(err);
    }

    log("[4/5] Removing logout marker...");
    let logout = format!("{}{}", target_auth.display(), LOGOUT_SUFFIX);
    let _ = fs::remove_file(logout);

    log("[5/5] Starting WorkBuddy...");
    if no_launch {
        log("      Launch skipped (--no-launch).");
    } else if !launch_for_kind(kind) {
        log("      Program not found automatically. Start target WorkBuddy manually.");
    }

    log_line(&format!(
        "installed {} -> {}",
        backup_auth.display(),
        target_auth.display()
    ))?;
    Ok(target_auth)
}

/// Restore the previous auth file, optionally from a specific history backup.
pub fn restore_credential_from(
    target_dir: &Path,
    kind: &str,
    backup_file: Option<&Path>,
    launch: bool,
    mut log: impl FnMut(&str),
) -> Result<PathBuf> {
    let target_auth = target_dir.join(AUTH_REL);
    let bak = match backup_file {
        Some(p) => p.to_path_buf(),
        None => with_suffix(&target_auth, ".bak"),
    };
    if !bak.is_file() {
        bail!("backup file not found: {}", bak.display());
    }
    let restore_bytes = fs::read(&bak)?;
    kill_workbuddy_processes();
    accounts::write_file_atomic(&target_auth, &restore_bytes, 10)?;
    let logout = format!("{}{}", target_auth.display(), LOGOUT_SUFFIX);
    let _ = fs::remove_file(logout);
    log_line(&format!("restored {} -> {}", bak.display(), target_auth.display()))?;
    log(&format!("[OK] Restored previous login file from: {}", bak.display()));
    if launch {
        launch_for_kind(kind);
    }
    Ok(target_auth)
}

pub fn restore_credential(
    target_dir: &Path,
    kind: &str,
    launch: bool,
    log: impl FnMut(&str),
) -> Result<PathBuf> {
    restore_credential_from(target_dir, kind, None, launch, log)
}
/// Decrypt an auth file and return the plaintext JSON value.
pub fn decrypt_auth_file(path: &Path, key_b64: &str) -> Result<Value> {
    let auth_path = resolve_auth_path(path)?;
    let mut value = read_json(&auth_path)?;
    let (key, kid) = parse_at_rest_key(key_b64)?;
    decrypt_value(&mut value, &key, &kid)?;
    Ok(value)
}

pub mod accounts;
pub use accounts::*;

pub mod proxy;
pub use proxy::*;

// ============================================================
// JWT helpers
// ============================================================

pub fn jwt_summary(token: &str) -> Option<(Value, String)> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let payload = URL_SAFE_NO_PAD.decode(parts[1]).ok()?;
    let value: Value = serde_json::from_slice(&payload).ok()?;
    let exp = value.get("exp").and_then(Value::as_u64);
    let now_s = (now_ms() / 1000) as u64;
    let status = match exp {
        Some(e) if e > now_s => format!("有效（剩余 {} 秒）", e - now_s),
        Some(e) => format!("已过期（{} 秒前）", now_s.saturating_sub(e)),
        None => "有效（无过期时间）".to_string(),
    };
    Some((value, status))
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
