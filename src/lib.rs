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

// ============================================================
// Migration engine
// ============================================================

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

pub fn kill_workbuddy_processes() {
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

pub fn launch_for_kind(kind: &str) -> bool {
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

pub fn install_credential(
    backup_path: &Path,
    target_dir: &Path,
    kind: &str,
    no_launch: bool,
    mut log: impl FnMut(&str),
) -> Result<PathBuf> {
    let backup_auth = resolve_auth_path(backup_path)?;
    let backup_value = read_json(&backup_auth)?;
    let meta = inspect_auth(&backup_value)?;
    log(&format!(
        "[OK] Backup verified: fields={}, keyId={}",
        meta.field_count,
        meta.key_id.as_deref().unwrap_or("?")
    ));

    let target_auth = target_dir.join(AUTH_REL);
    log(&format!("Target config dir: {}", target_dir.display()));
    log("[1/5] Stopping WorkBuddy processes...");
    kill_workbuddy_processes();

    log("[2/5] Backing up existing target login file...");
    if let Some(parent) = target_auth.parent() {
        fs::create_dir_all(parent)?;
    }
    if target_auth.is_file() {
        let bak = with_suffix(&target_auth, ".bak");
        fs::copy(&target_auth, &bak)
            .with_context(|| format!("failed to back up {}", target_auth.display()))?;
        log(&format!("      Backup saved as: {}", bak.display()));
    } else {
        log("      No existing login file, skip backup.");
    }

    log("[3/5] Writing new login credential...");
    fs::copy(&backup_auth, &target_auth)
        .with_context(|| format!("failed to write {}", target_auth.display()))?;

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

pub fn restore_credential(
    target_dir: &Path,
    kind: &str,
    launch: bool,
    mut log: impl FnMut(&str),
) -> Result<PathBuf> {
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
    log(&format!("[OK] Restored previous login file from: {}", bak.display()));
    if launch {
        launch_for_kind(kind);
    }
    Ok(target_auth)
}

/// Decrypt an auth file and return the plaintext JSON value.
pub fn decrypt_auth_file(path: &Path, key_b64: &str) -> Result<Value> {
    let auth_path = resolve_auth_path(path)?;
    let mut value = read_json(&auth_path)?;
    let (key, kid) = parse_at_rest_key(key_b64)?;
    decrypt_value(&mut value, &key, &kid)?;
    Ok(value)
}

// ============================================================
// Multi-account store
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeta {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub uid: Option<String>,
    #[serde(default)]
    pub nickname: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub exported_at: u64,
    #[serde(default)]
    pub key_id: Option<String>,
    #[serde(default)]
    pub expires_at: Option<u64>,
    #[serde(default)]
    pub refresh_expires_at: Option<u64>,
    #[serde(default)]
    pub field_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountsIndex {
    #[serde(default)]
    pub accounts: Vec<AccountMeta>,
}

pub fn default_accounts_dir() -> PathBuf {
    if let Some(p) = env::var_os("WORKBUDDY_ACCOUNTS_DIR") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("workbuddy-accounts");
        }
    }
    PathBuf::from("workbuddy-accounts")
}

fn index_path(accounts_dir: &Path) -> PathBuf {
    accounts_dir.join("index.json")
}

fn meta_path(accounts_dir: &Path, id: &str) -> PathBuf {
    accounts_dir.join(id).join("meta.json")
}

pub fn account_auth_path(accounts_dir: &Path, id: &str) -> PathBuf {
    accounts_dir.join(id).join(AUTH_REL)
}

pub fn account_backup_dir(accounts_dir: &Path, id: &str) -> PathBuf {
    accounts_dir.join(id)
}

pub fn load_accounts(accounts_dir: &Path) -> AccountsIndex {
    if let Ok(text) = fs::read_to_string(index_path(accounts_dir)) {
        if let Ok(idx) = serde_json::from_str::<AccountsIndex>(&text) {
            return idx;
        }
    }
    // Rebuild from per-account meta.json files if index is missing/corrupt.
    let mut accounts = Vec::new();
    if let Ok(entries) = fs::read_dir(accounts_dir) {
        for entry in entries.flatten() {
            let path = entry.path().join("meta.json");
            if let Ok(text) = fs::read_to_string(&path) {
                if let Ok(meta) = serde_json::from_str::<AccountMeta>(&text) {
                    accounts.push(meta);
                }
            }
        }
    }
    accounts.sort_by_key(|a| std::cmp::Reverse(a.exported_at));
    AccountsIndex { accounts }
}

fn save_accounts(accounts_dir: &Path, index: &AccountsIndex) -> Result<()> {
    fs::create_dir_all(accounts_dir)?;
    let text = serde_json::to_string_pretty(index)?;
    fs::write(index_path(accounts_dir), text)?;
    Ok(())
}

pub fn list_accounts(accounts_dir: &Path) -> Vec<AccountMeta> {
    let mut accounts = load_accounts(accounts_dir).accounts;
    accounts.sort_by_key(|a| std::cmp::Reverse(a.exported_at));
    accounts
}

pub fn find_account(accounts_dir: &Path, id_or_label: &str) -> Option<AccountMeta> {
    let accounts = list_accounts(accounts_dir);
    accounts
        .iter()
        .find(|a| a.id == id_or_label)
        .or_else(|| {
            accounts
                .iter()
                .find(|a| a.label.eq_ignore_ascii_case(id_or_label))
        })
        .cloned()
}

fn slug_from_label(label: &str) -> String {
    let mut slug = String::new();
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(24).collect();
    if slug.is_empty() {
        "account".to_string()
    } else {
        slug
    }
}

fn make_account_id(label: &str, existing: &[AccountMeta]) -> String {
    let slug = slug_from_label(label);
    let base = format!("{}-{:x}", slug, (now_ms() as u64) & 0xffff_ffff);
    let mut id = base.clone();
    let mut n = 1;
    while existing.iter().any(|a| a.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

fn read_snapshot_nickname(config_dir: &Path, uid: Option<&str>) -> Option<String> {
    let snapshot = config_dir.join("storage/skeleton/account-snapshot.json");
    let value = read_json(&snapshot).ok()?;
    if let Some(uid) = uid {
        let snap_uid = value.pointer("/primary/uid").and_then(Value::as_str);
        if snap_uid.is_some() && snap_uid != Some(uid) {
            return None;
        }
    }
    value
        .pointer("/primary/nickname")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Export the current login state into the multi-account store.
/// If an account with the same label exists, it is overwritten.
pub fn export_account(
    config_dir: &Path,
    accounts_dir: &Path,
    label: &str,
    key_b64: Option<&str>,
) -> Result<AccountMeta> {
    let label = label.trim();
    if label.is_empty() {
        bail!("账号备注不能为空");
    }
    let src_auth = config_dir.join(AUTH_REL);
    if !src_auth.is_file() {
        bail!(
            "找不到源登录文件: {}\n请确认本机 WorkBuddy 已登录。",
            src_auth.display()
        );
    }
    let value = read_json(&src_auth)?;
    let info = inspect_auth(&value)?;

    let mut nickname = read_snapshot_nickname(config_dir, info.uid.as_deref());
    let mut phone: Option<String> = None;
    if let Some(key_arg) = key_b64.filter(|s| !s.trim().is_empty()) {
        if let Ok((key, kid)) = parse_at_rest_key(key_arg) {
            if info.key_id.as_deref() == Some(kid.as_str()) {
                let mut decrypted = value.clone();
                if decrypt_value(&mut decrypted, &key, &kid).is_ok() {
                    if let Some(n) = decrypted
                        .pointer("/account/nickname")
                        .and_then(Value::as_str)
                    {
                        if !n.is_empty() {
                            nickname = Some(n.to_string());
                        }
                    }
                    phone = decrypted
                        .pointer("/account/phoneNumber")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
            }
        }
    }

    let mut index = load_accounts(accounts_dir);
    let existing = index
        .accounts
        .iter()
        .find(|a| a.label.eq_ignore_ascii_case(label))
        .cloned();
    let id = match &existing {
        Some(a) => a.id.clone(),
        None => make_account_id(label, &index.accounts),
    };

    let dest_dir = accounts_dir.join(&id);
    let dest_auth = dest_dir.join(AUTH_REL);
    if let Some(parent) = dest_auth.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&src_auth, &dest_auth)
        .with_context(|| format!("failed to copy {} to {}", src_auth.display(), dest_auth.display()))?;
    let src_keyblob = config_dir.join("keyblob");
    if src_keyblob.is_file() {
        let _ = fs::copy(&src_keyblob, dest_dir.join("keyblob"));
    }

    let meta = AccountMeta {
        id: id.clone(),
        label: label.to_string(),
        uid: info.uid.clone(),
        nickname,
        phone,
        exported_at: now_ms() as u64,
        key_id: info.key_id.clone(),
        expires_at: info.expires_at_ms,
        refresh_expires_at: info.refresh_expires_at_ms,
        field_count: info.field_count,
    };
    fs::write(meta_path(accounts_dir, &id), serde_json::to_string_pretty(&meta)?)?;

    if let Some(pos) = index.accounts.iter().position(|a| a.id == id) {
        index.accounts[pos] = meta.clone();
    } else {
        index.accounts.push(meta.clone());
    }
    save_accounts(accounts_dir, &index)?;
    log_line(&format!(
        "account exported: id={} label={} uid={}",
        id,
        label,
        meta.uid.as_deref().unwrap_or("?")
    ))?;
    Ok(meta)
}

pub fn remove_account(accounts_dir: &Path, id_or_label: &str) -> Result<AccountMeta> {
    let mut index = load_accounts(accounts_dir);
    let Some(meta) = find_account(accounts_dir, id_or_label) else {
        bail!("未找到账号: {id_or_label}");
    };
    let dir = accounts_dir.join(&meta.id);
    if dir.is_dir() {
        fs::remove_dir_all(&dir)
            .with_context(|| format!("failed to remove {}", dir.display()))?;
    }
    index.accounts.retain(|a| a.id != meta.id);
    save_accounts(accounts_dir, &index)?;
    log_line(&format!("account removed: id={} label={}", meta.id, meta.label))?;
    Ok(meta)
}

pub fn rename_account(accounts_dir: &Path, id_or_label: &str, new_label: &str) -> Result<AccountMeta> {
    let new_label = new_label.trim();
    if new_label.is_empty() {
        bail!("账号备注不能为空");
    }
    let mut index = load_accounts(accounts_dir);
    let Some(mut meta) = find_account(accounts_dir, id_or_label) else {
        bail!("未找到账号: {id_or_label}");
    };
    if index
        .accounts
        .iter()
        .any(|a| a.id != meta.id && a.label.eq_ignore_ascii_case(new_label))
    {
        bail!("已存在同名账号: {new_label}");
    }
    meta.label = new_label.to_string();
    fs::write(meta_path(accounts_dir, &meta.id), serde_json::to_string_pretty(&meta)?)?;
    if let Some(pos) = index.accounts.iter().position(|a| a.id == meta.id) {
        index.accounts[pos] = meta.clone();
    }
    save_accounts(accounts_dir, &index)?;
    Ok(meta)
}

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

    #[test]
    fn account_store_add_rename_remove() {
        let dir = env::temp_dir().join(format!("wb-acct-test-{}", now_ms()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Build a tiny fake store entry by hand.
        let id = "demo-1";
        let acct = dir.join(id);
        fs::create_dir_all(acct.join("auth")).unwrap();
        fs::write(acct.join("auth/workbuddy-desktop.info"), "{}").unwrap();
        let meta = AccountMeta {
            id: id.to_string(),
            label: "测试账号".to_string(),
            uid: Some("uid-1".to_string()),
            exported_at: 1,
            ..Default::default()
        };
        fs::write(acct.join("meta.json"), serde_json::to_string(&meta).unwrap()).unwrap();
        save_accounts(&dir, &AccountsIndex { accounts: vec![meta.clone()] }).unwrap();
        assert_eq!(list_accounts(&dir).len(), 1);
        assert_eq!(find_account(&dir, "测试账号").unwrap().id, id);
        let renamed = rename_account(&dir, id, "新名字").unwrap();
        assert_eq!(renamed.label, "新名字");
        remove_account(&dir, "新名字").unwrap();
        assert!(list_accounts(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
