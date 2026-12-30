// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// 多账号账号库、主密码加密（AES-256-GCM + PBKDF2）、DPAPI 自动解锁、账号库打包导入导出。

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

use crate::{
    decrypt_value, inspect_auth, is_known_key_id, log_line, now_ms, parse_at_rest_key, read_json,
    AUTH_REL, file_version, discover_workbuddy_exe,
};

const VAULT_FILE: &str = "vault.json";
const VAULT_DPAPI_FILE: &str = "vault.dpapi";
const ENC_INDEX_FILE: &str = "index.enc";
const VAULT_MAGIC: &str = "workbuddy-vault-v1-ok";
const VAULT_AAD_VERIFIER: &[u8] = b"wb-vault-verifier";
const VAULT_AAD_INDEX: &[u8] = b"wb-account-index";
const PBKDF2_ITERATIONS: u32 = 120_000;

// ============================================================
// Data types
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
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub key_compatible: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountsIndex {
    #[serde(default)]
    pub accounts: Vec<AccountMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultFile {
    version: u32,
    salt: String,
    iterations: u32,
    verifier: String,
    #[serde(default)]
    created_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct PackFile {
    format: String,
    salt: String,
    iterations: u32,
    data: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct PackAccount {
    meta: AccountMeta,
    auth: String,
    #[serde(default)]
    keyblob: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PackData {
    accounts: Vec<PackAccount>,
}

// ============================================================
// Low-level crypto helpers
// ============================================================

fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).map_err(|e| anyhow::anyhow!("生成随机数失败: {e}"))?;
    Ok(buf)
}

fn aes_seal(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Result<String> {
    let nonce_bytes = random_bytes(12)?;
    let cipher = Aes256Gcm::new_from_slice(key).context("invalid AES key")?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(nonce, Payload { msg: plaintext, aad })
        .map_err(|_| anyhow::anyhow!("加密失败"))?;
    let mut out = nonce_bytes;
    out.extend_from_slice(&ct);
    Ok(STANDARD.encode(out))
}

fn aes_open(key: &[u8; 32], sealed_b64: &str, aad: &[u8]) -> Result<Vec<u8>> {
    let raw = STANDARD
        .decode(sealed_b64.trim())
        .context("密文不是有效的 Base64")?;
    if raw.len() < 12 + 16 {
        bail!("密文长度无效");
    }
    let (nonce_bytes, ct) = raw.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(key).context("invalid AES key")?;
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher
        .decrypt(nonce, Payload { msg: ct, aad })
        .map_err(|_| anyhow::anyhow!("解密失败：密码错误或数据已损坏"))
}

fn derive_key(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut out);
    out
}

fn auth_aad(id: &str) -> Vec<u8> {
    format!("wb-account-auth:{id}").into_bytes()
}

fn keyblob_aad(id: &str) -> Vec<u8> {
    format!("wb-account-keyblob:{id}").into_bytes()
}

// ============================================================
// DPAPI (Windows only, no extra crates)
// ============================================================

#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            data_in: *const DataBlob,
            description: *const u16,
            optional_entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt_struct: *const c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            data_in: *const DataBlob,
            description: *mut *mut u16,
            optional_entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt_struct: *const c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        let input = DataBlob {
            cb_data: data.len() as u32,
            pb_data: data.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return None;
        }
        let result = unsafe {
            std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec()
        };
        unsafe {
            LocalFree(output.pb_data as *mut c_void);
        }
        Some(result)
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        let input = DataBlob {
            cb_data: data.len() as u32,
            pb_data: data.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return None;
        }
        let result = unsafe {
            std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec()
        };
        unsafe {
            LocalFree(output.pb_data as *mut c_void);
        }
        Some(result)
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn protect(_data: &[u8]) -> Option<Vec<u8>> {
        None
    }
    pub fn unprotect(_data: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

// ============================================================
// Secure delete / atomic write
// ============================================================

pub fn secure_remove_file(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_file() {
            if let Ok(mut f) = OpenOptions::new().write(true).open(path) {
                let zeros = [0u8; 8192];
                let mut remaining = meta.len();
                while remaining > 0 {
                    let n = remaining.min(zeros.len() as u64) as usize;
                    if f.write_all(&zeros[..n]).is_err() {
                        break;
                    }
                    remaining -= n as u64;
                }
                let _ = f.sync_all();
            }
        }
    }
    let _ = fs::remove_file(path);
}

pub fn secure_remove_dir(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                secure_remove_dir(&path);
            } else {
                secure_remove_file(&path);
            }
        }
    }
    let _ = fs::remove_dir_all(dir);
}

pub fn write_file_atomic(dst: &Path, bytes: &[u8], retries: u32) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = dst
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let tmp = dst
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{file_name}.tmp-{}", std::process::id()));
    fs::write(&tmp, bytes).with_context(|| format!("无法写入临时文件 {}", tmp.display()))?;
    let attempts = retries.max(1);
    let mut last_err: Option<std::io::Error> = None;
    for i in 0..attempts {
        match fs::rename(&tmp, dst) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if i + 1 < attempts {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("替换文件失败")))
    .with_context(|| format!("替换文件失败 {}", dst.display()))
}

pub fn format_timestamp(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ============================================================
// Vault management
// ============================================================

pub fn vault_enabled(accounts_dir: &Path) -> bool {
    accounts_dir.join(VAULT_FILE).is_file()
}

pub fn vault_dpapi_available(accounts_dir: &Path) -> bool {
    accounts_dir.join(VAULT_DPAPI_FILE).is_file()
}

fn ensure_unlocked<'a>(accounts_dir: &Path, key: Option<&'a [u8; 32]>) -> Result<Option<&'a [u8; 32]>> {
    if vault_enabled(accounts_dir) {
        match key {
            Some(k) => Ok(Some(k)),
            None => bail!("账号库已启用主密码保护，请先解锁"),
        }
    } else {
        Ok(None)
    }
}

fn load_vault_file(accounts_dir: &Path) -> Result<VaultFile> {
    let path = accounts_dir.join(VAULT_FILE);
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("无法读取 {}", path.display()))?;
    serde_json::from_str(&raw).context("vault.json 格式无效")
}

fn verify_key(vault: &VaultFile, key: &[u8; 32]) -> Result<()> {
    let plain = aes_open(key, &vault.verifier, VAULT_AAD_VERIFIER)
        .context("主密码错误")?;
    if plain != VAULT_MAGIC.as_bytes() {
        bail!("主密码验证失败");
    }
    Ok(())
}

pub fn unlock_vault_password(accounts_dir: &Path, password: &str) -> Result<[u8; 32]> {
    let vault = load_vault_file(accounts_dir)?;
    let salt = STANDARD.decode(&vault.salt).context("vault salt 无效")?;
    let key = derive_key(password, &salt, vault.iterations);
    verify_key(&vault, &key)?;
    Ok(key)
}

pub fn unlock_vault_dpapi(accounts_dir: &Path) -> Result<[u8; 32]> {
    let vault = load_vault_file(accounts_dir)?;
    let path = accounts_dir.join(VAULT_DPAPI_FILE);
    let raw = STANDARD
        .decode(fs::read_to_string(&path).context("缺少 DPAPI 密钥文件")?.trim())
        .context("DPAPI 密钥文件无效")?;
    let key_bytes = dpapi::unprotect(&raw).context("DPAPI 解密失败（可能换了用户或电脑）")?;
    if key_bytes.len() != 32 {
        bail!("DPAPI 密钥长度无效");
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&key_bytes);
    verify_key(&vault, &key)?;
    Ok(key)
}

pub fn try_unlock_vault(accounts_dir: &Path) -> Option<[u8; 32]> {
    unlock_vault_dpapi(accounts_dir).ok()
}

fn write_vault_files(accounts_dir: &Path, key: &[u8; 32], salt: &[u8], iterations: u32) -> Result<()> {
    let verifier = aes_seal(key, VAULT_MAGIC.as_bytes(), VAULT_AAD_VERIFIER)?;
    let vault = VaultFile {
        version: 1,
        salt: STANDARD.encode(salt),
        iterations,
        verifier,
        created_at: now_ms() as u64,
    };
    write_file_atomic(
        &accounts_dir.join(VAULT_FILE),
        serde_json::to_string_pretty(&vault)?.as_bytes(),
        5,
    )?;
    let dpapi_path = accounts_dir.join(VAULT_DPAPI_FILE);
    if let Some(wrapped) = dpapi::protect(key) {
        write_file_atomic(&dpapi_path, STANDARD.encode(wrapped).as_bytes(), 5)?;
    } else {
        let _ = fs::remove_file(&dpapi_path);
    }
    Ok(())
}

fn read_account_raw(dir: &Path, meta: &AccountMeta, key: Option<&[u8; 32]>) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    let acct_dir = dir.join(&meta.id);
    if vault_enabled(dir) {
        let key = key.context("账号库已加密，需要解锁")?;
        let auth_enc = fs::read_to_string(acct_dir.join("auth.enc"))
            .with_context(|| format!("找不到账号数据: {}", acct_dir.join("auth.enc").display()))?;
        let auth = aes_open(key, &auth_enc, &auth_aad(&meta.id))?;
        let keyblob = fs::read_to_string(acct_dir.join("keyblob.enc"))
            .ok()
            .and_then(|s| aes_open(key, &s, &keyblob_aad(&meta.id)).ok());
        Ok((auth, keyblob))
    } else {
        let auth = fs::read(acct_dir.join(AUTH_REL))
            .with_context(|| format!("找不到账号数据: {}", acct_dir.join(AUTH_REL).display()))?;
        let kb_path = acct_dir.join("keyblob");
        let keyblob = if kb_path.is_file() { fs::read(kb_path).ok() } else { None };
        Ok((auth, keyblob))
    }
}

fn write_account_raw(dir: &Path, id: &str, auth: &[u8], keyblob: Option<&[u8]>, key: Option<&[u8; 32]>) -> Result<()> {
    let acct_dir = dir.join(id);
    fs::create_dir_all(&acct_dir)?;
    if vault_enabled(dir) {
        let key = key.context("账号库已加密，需要解锁")?;
        let auth_enc = aes_seal(key, auth, &auth_aad(id))?;
        write_file_atomic(&acct_dir.join("auth.enc"), auth_enc.as_bytes(), 5)?;
        if let Some(kb) = keyblob {
            let kb_enc = aes_seal(key, kb, &keyblob_aad(id))?;
            write_file_atomic(&acct_dir.join("keyblob.enc"), kb_enc.as_bytes(), 5)?;
        }
        let _ = fs::remove_file(acct_dir.join(AUTH_REL));
        let _ = fs::remove_file(acct_dir.join("keyblob"));
        let _ = fs::remove_file(acct_dir.join("meta.json"));
    } else {
        write_file_atomic(&acct_dir.join(AUTH_REL), auth, 5)?;
        if let Some(kb) = keyblob {
            write_file_atomic(&acct_dir.join("keyblob"), kb, 5)?;
        }
    }
    Ok(())
}

/// Read the raw (at-rest encrypted) auth JSON of a saved account.
pub fn account_auth_bytes(
    accounts_dir: &Path,
    key: Option<&[u8; 32]>,
    id: &str,
) -> Result<Vec<u8>> {
    let key = ensure_unlocked(accounts_dir, key)?;
    let index = load_accounts(accounts_dir, key)?;
    let meta = index
        .accounts
        .iter()
        .find(|a| a.id == id)
        .with_context(|| format!("未找到已保存账号: {id}"))?;
    let (auth, _keyblob) = read_account_raw(accounts_dir, meta, key)?;
    Ok(auth)
}

/// Replace a saved account's auth JSON (used when the proxy refreshes its
/// access token in the background) and update expiry metadata in the index.
pub fn update_account_auth(
    accounts_dir: &Path,
    key: Option<&[u8; 32]>,
    id: &str,
    auth_bytes: &[u8],
) -> Result<()> {
    let key_eff = ensure_unlocked(accounts_dir, key)?;
    let value: Value =
        serde_json::from_slice(auth_bytes).context("刷新后的登录数据不是有效 JSON")?;
    let info = inspect_auth(&value)?;
    let mut index = load_accounts(accounts_dir, key_eff)?;
    let pos = index
        .accounts
        .iter()
        .position(|a| a.id == id)
        .with_context(|| format!("未找到已保存账号: {id}"))?;
    let keyblob = read_account_raw(accounts_dir, &index.accounts[pos], key_eff)?.1;
    write_account_raw(accounts_dir, id, auth_bytes, keyblob.as_deref(), key_eff)?;
    {
        let meta = &mut index.accounts[pos];
        meta.expires_at = info.expires_at_ms;
        meta.refresh_expires_at = info.refresh_expires_at_ms;
        meta.key_id = info.key_id;
        meta.field_count = info.field_count;
        if !vault_enabled(accounts_dir) {
            write_file_atomic(
                &meta_path(accounts_dir, id),
                serde_json::to_string_pretty(meta)?.as_bytes(),
                5,
            )?;
        }
    }
    save_accounts(accounts_dir, key_eff, &index)?;
    Ok(())
}

/// Enable master-password protection, migrating any existing plaintext accounts.
pub fn init_vault(accounts_dir: &Path, password: &str) -> Result<[u8; 32]> {
    if vault_enabled(accounts_dir) {
        bail!("账号库已经启用主密码保护");
    }
    if password.chars().count() < 4 {
        bail!("主密码至少需要 4 个字符");
    }
    fs::create_dir_all(accounts_dir)?;
    let index = read_index_plain(accounts_dir);
    let mut payloads = Vec::new();
    for meta in &index.accounts {
        let acct_dir = accounts_dir.join(&meta.id);
        let auth = fs::read(acct_dir.join(AUTH_REL))
            .with_context(|| format!("无法读取账号 {} 的登录文件", meta.label))?;
        let kb_path = acct_dir.join("keyblob");
        let kb = if kb_path.is_file() { fs::read(&kb_path).ok() } else { None };
        payloads.push((meta.clone(), auth, kb));
    }

    let salt = random_bytes(16)?;
    let key = derive_key(password, &salt, PBKDF2_ITERATIONS);
    for (meta, auth, kb) in &payloads {
        let acct_dir = accounts_dir.join(&meta.id);
        fs::create_dir_all(&acct_dir)?;
        let auth_enc = aes_seal(&key, auth, &auth_aad(&meta.id))?;
        write_file_atomic(&acct_dir.join("auth.enc"), auth_enc.as_bytes(), 5)?;
        if let Some(kb) = kb {
            let kb_enc = aes_seal(&key, kb, &keyblob_aad(&meta.id))?;
            write_file_atomic(&acct_dir.join("keyblob.enc"), kb_enc.as_bytes(), 5)?;
        }
    }
    let index_json = serde_json::to_string(&index)?;
    let sealed_index = aes_seal(&key, index_json.as_bytes(), VAULT_AAD_INDEX)?;
    write_file_atomic(&accounts_dir.join(ENC_INDEX_FILE), sealed_index.as_bytes(), 5)?;
    // Write vault.json last so a failure above leaves the plaintext store intact.
    write_vault_files(accounts_dir, &key, &salt, PBKDF2_ITERATIONS)?;

    // Remove plaintext remnants after successful migration.
    for (meta, _, _) in &payloads {
        let acct_dir = accounts_dir.join(&meta.id);
        secure_remove_file(&acct_dir.join(AUTH_REL));
        secure_remove_file(&acct_dir.join("keyblob"));
        secure_remove_file(&acct_dir.join("meta.json"));
    }
    let _ = fs::remove_file(accounts_dir.join("index.json"));
    log_line("vault enabled (master password)")?;
    Ok(key)
}

/// Change the master password and re-encrypt all account data.
pub fn change_vault_password(accounts_dir: &Path, old_key: &[u8; 32], new_password: &str) -> Result<[u8; 32]> {
    if !vault_enabled(accounts_dir) {
        bail!("账号库尚未启用主密码保护");
    }
    if new_password.chars().count() < 4 {
        bail!("主密码至少需要 4 个字符");
    }
    let index = load_accounts(accounts_dir, Some(old_key))?;
    let mut payloads = Vec::new();
    for meta in &index.accounts {
        let (auth, kb) = read_account_raw(accounts_dir, meta, Some(old_key))?;
        payloads.push((meta.id.clone(), auth, kb));
    }
    let salt = random_bytes(16)?;
    let new_key = derive_key(new_password, &salt, PBKDF2_ITERATIONS);
    for (id, auth, kb) in &payloads {
        let acct_dir = accounts_dir.join(id);
        let auth_enc = aes_seal(&new_key, auth, &auth_aad(id))?;
        write_file_atomic(&acct_dir.join("auth.enc"), auth_enc.as_bytes(), 5)?;
        if let Some(kb) = kb {
            let kb_enc = aes_seal(&new_key, kb, &keyblob_aad(id))?;
            write_file_atomic(&acct_dir.join("keyblob.enc"), kb_enc.as_bytes(), 5)?;
        }
    }
    let index_json = serde_json::to_string(&index)?;
    let sealed_index = aes_seal(&new_key, index_json.as_bytes(), VAULT_AAD_INDEX)?;
    write_file_atomic(&accounts_dir.join(ENC_INDEX_FILE), sealed_index.as_bytes(), 5)?;
    write_vault_files(accounts_dir, &new_key, &salt, PBKDF2_ITERATIONS)?;
    log_line("vault password changed")?;
    Ok(new_key)
}

/// Remove master-password protection and write all accounts back to plaintext layout.
pub fn disable_vault(accounts_dir: &Path, key: &[u8; 32]) -> Result<()> {
    if !vault_enabled(accounts_dir) {
        bail!("账号库未启用主密码保护");
    }
    let index = load_accounts(accounts_dir, Some(key))?;
    let mut payloads = Vec::new();
    for meta in &index.accounts {
        let (auth, kb) = read_account_raw(accounts_dir, meta, Some(key))?;
        payloads.push((meta.id.clone(), auth, kb));
    }
    // Switch files to plaintext first, then remove vault markers.
    let _ = fs::remove_file(accounts_dir.join(VAULT_FILE));
    let _ = fs::remove_file(accounts_dir.join(VAULT_DPAPI_FILE));
    for (id, auth, kb) in &payloads {
        write_account_raw(accounts_dir, id, auth, kb.as_deref(), None)?;
    }
    let _ = fs::remove_file(accounts_dir.join(ENC_INDEX_FILE));
    let mut plain_index = index.clone();
    for meta in &mut plain_index.accounts {
        let _ = fs::write(
            meta_path(accounts_dir, &meta.id),
            serde_json::to_string_pretty(meta)?,
        );
    }
    write_index_plain(accounts_dir, &plain_index)?;
    log_line("vault disabled")?;
    Ok(())
}

// ============================================================
// Plaintext index helpers (pre-vault / no-vault mode)
// ============================================================

fn index_path(accounts_dir: &Path) -> PathBuf {
    accounts_dir.join("index.json")
}

fn meta_path(accounts_dir: &Path, id: &str) -> PathBuf {
    accounts_dir.join(id).join("meta.json")
}

fn read_index_plain(accounts_dir: &Path) -> AccountsIndex {
    if let Ok(text) = fs::read_to_string(index_path(accounts_dir)) {
        if let Ok(idx) = serde_json::from_str::<AccountsIndex>(&text) {
            return idx;
        }
    }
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

fn write_index_plain(accounts_dir: &Path, index: &AccountsIndex) -> Result<()> {
    fs::create_dir_all(accounts_dir)?;
    let text = serde_json::to_string_pretty(index)?;
    write_file_atomic(&index_path(accounts_dir), text.as_bytes(), 5)
}

// ============================================================
// Store paths / public API
// ============================================================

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

pub fn account_auth_path(accounts_dir: &Path, id: &str) -> PathBuf {
    if vault_enabled(accounts_dir) {
        accounts_dir.join(id).join("auth.enc")
    } else {
        accounts_dir.join(id).join(AUTH_REL)
    }
}

pub fn account_backup_dir(accounts_dir: &Path, id: &str) -> PathBuf {
    accounts_dir.join(id)
}

pub fn load_accounts(accounts_dir: &Path, key: Option<&[u8; 32]>) -> Result<AccountsIndex> {
    if vault_enabled(accounts_dir) {
        let key = key.context("账号库已启用主密码保护，请先解锁")?;
        let path = accounts_dir.join(ENC_INDEX_FILE);
        let sealed = fs::read_to_string(&path).with_context(|| format!("无法读取 {}", path.display()))?;
        let plain = aes_open(key, sealed.trim(), VAULT_AAD_INDEX)?;
        let index: AccountsIndex = serde_json::from_slice(&plain).context("账号索引损坏")?;
        Ok(index)
    } else {
        Ok(read_index_plain(accounts_dir))
    }
}

fn save_accounts(accounts_dir: &Path, key: Option<&[u8; 32]>, index: &AccountsIndex) -> Result<()> {
    if vault_enabled(accounts_dir) {
        let key = key.context("账号库已启用主密码保护，请先解锁")?;
        let json = serde_json::to_string(index)?;
        let sealed = aes_seal(key, json.as_bytes(), VAULT_AAD_INDEX)?;
        write_file_atomic(&accounts_dir.join(ENC_INDEX_FILE), sealed.as_bytes(), 5)
    } else {
        write_index_plain(accounts_dir, index)
    }
}

pub fn list_accounts(accounts_dir: &Path, key: Option<&[u8; 32]>) -> Result<Vec<AccountMeta>> {
    let mut accounts = load_accounts(accounts_dir, key)?.accounts;
    accounts.sort_by_key(|a| std::cmp::Reverse(a.exported_at));
    Ok(accounts)
}

pub fn find_account(
    accounts_dir: &Path,
    key: Option<&[u8; 32]>,
    id_or_label: &str,
) -> Result<Option<AccountMeta>> {
    let accounts = list_accounts(accounts_dir, key)?;
    Ok(accounts
        .iter()
        .find(|a| a.id == id_or_label)
        .or_else(|| accounts.iter().find(|a| a.label.eq_ignore_ascii_case(id_or_label)))
        .cloned())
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

fn app_version_for_source(config_dir: &Path) -> Option<String> {
    let kind = if config_dir.ends_with(".workbuddy-ai") {
        "workbuddy-ai"
    } else {
        "workbuddy"
    };
    discover_workbuddy_exe(kind).and_then(|exe| file_version(&exe))
}

/// Core: store auth bytes as a named account (overwriting same label) and update index.
fn store_account_bytes(
    accounts_dir: &Path,
    vault_key: Option<&[u8; 32]>,
    label: &str,
    auth_bytes: Vec<u8>,
    keyblob: Option<Vec<u8>>,
    mut meta: AccountMeta,
) -> Result<AccountMeta> {
    let key = ensure_unlocked(accounts_dir, vault_key)?;
    let mut index = load_accounts(accounts_dir, key)?;
    let existing = index
        .accounts
        .iter()
        .find(|a| a.label.eq_ignore_ascii_case(label))
        .cloned();
    let id = match &existing {
        Some(a) => a.id.clone(),
        None => make_account_id(label, &index.accounts),
    };
    meta.id = id.clone();
    meta.label = label.to_string();
    write_account_raw(accounts_dir, &id, &auth_bytes, keyblob.as_deref(), key)?;
    if !vault_enabled(accounts_dir) {
        write_file_atomic(
            &meta_path(accounts_dir, &id),
            serde_json::to_string_pretty(&meta)?.as_bytes(),
            5,
        )?;
    }
    if let Some(pos) = index.accounts.iter().position(|a| a.id == id) {
        index.accounts[pos] = meta.clone();
    } else {
        index.accounts.push(meta.clone());
    }
    save_accounts(accounts_dir, key, &index)?;
    Ok(meta)
}

fn build_meta_from_auth(
    config_dir: Option<&Path>,
    value: &Value,
    key_b64: Option<&str>,
) -> Result<AccountMeta> {
    let info = inspect_auth(value)?;
    let mut nickname = config_dir.and_then(|d| read_snapshot_nickname(d, info.uid.as_deref()));
    let mut phone: Option<String> = None;
    if let Some(key_arg) = key_b64.filter(|s| !s.trim().is_empty()) {
        if let Ok((key, kid)) = parse_at_rest_key(key_arg) {
            if info.key_id.as_deref() == Some(kid.as_str()) {
                let mut decrypted = value.clone();
                if decrypt_value(&mut decrypted, &key, &kid).is_ok() {
                    if let Some(n) = decrypted.pointer("/account/nickname").and_then(Value::as_str) {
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
    let app_version = config_dir.and_then(app_version_for_source);
    let key_compatible = info.key_id.as_deref().map(is_known_key_id);
    Ok(AccountMeta {
        id: String::new(),
        label: String::new(),
        uid: info.uid.clone(),
        nickname,
        phone,
        exported_at: now_ms() as u64,
        key_id: info.key_id.clone(),
        expires_at: info.expires_at_ms,
        refresh_expires_at: info.refresh_expires_at_ms,
        field_count: info.field_count,
        app_version,
        key_compatible,
    })
}

/// Export the current login state into the multi-account store.
pub fn export_account(
    config_dir: &Path,
    accounts_dir: &Path,
    label: &str,
    key_b64: Option<&str>,
    vault_key: Option<&[u8; 32]>,
) -> Result<AccountMeta> {
    let label = label.trim();
    if label.is_empty() {
        bail!("账号备注不能为空");
    }
    ensure_unlocked(accounts_dir, vault_key)?;
    let src_auth = config_dir.join(AUTH_REL);
    if !src_auth.is_file() {
        bail!(
            "找不到源登录文件: {}\n请确认本机 WorkBuddy 已登录。",
            src_auth.display()
        );
    }
    let auth_bytes = fs::read(&src_auth)
        .with_context(|| format!("无法读取 {}", src_auth.display()))?;
    let value: Value = serde_json::from_slice(&auth_bytes).context("源登录文件不是有效 JSON")?;
    let meta = build_meta_from_auth(Some(config_dir), &value, key_b64)?;
    let kb_path = config_dir.join("keyblob");
    let keyblob = if kb_path.is_file() { fs::read(&kb_path).ok() } else { None };
    let meta = store_account_bytes(accounts_dir, vault_key, label, auth_bytes, keyblob, meta)?;
    log_line(&format!(
        "account exported: id={} label={} uid={}",
        meta.id,
        meta.label,
        meta.uid.as_deref().unwrap_or("?")
    ))?;
    Ok(meta)
}

/// Import a legacy backup folder (containing auth/workbuddy-desktop.info) as a named account.
pub fn import_backup_account(
    backup_path: &Path,
    accounts_dir: &Path,
    label: &str,
    key_b64: Option<&str>,
    vault_key: Option<&[u8; 32]>,
) -> Result<AccountMeta> {
    let label = label.trim();
    if label.is_empty() {
        bail!("账号备注不能为空");
    }
    ensure_unlocked(accounts_dir, vault_key)?;
    let auth_path = crate::resolve_auth_path(backup_path)?;
    let auth_bytes = fs::read(&auth_path)
        .with_context(|| format!("无法读取 {}", auth_path.display()))?;
    let value: Value = serde_json::from_slice(&auth_bytes).context("备份文件不是有效 JSON")?;
    let meta = build_meta_from_auth(
        auth_path.parent().and_then(|p| p.parent()),
        &value,
        key_b64,
    )?;
    let kb_candidates = [
        auth_path.parent().and_then(|p| p.parent()).map(|p| p.join("keyblob")),
        Some(backup_path.join("keyblob")),
    ];
    let mut keyblob = None;
    for c in kb_candidates.into_iter().flatten() {
        if c.is_file() {
            keyblob = fs::read(&c).ok();
            if keyblob.is_some() {
                break;
            }
        }
    }
    let meta = store_account_bytes(accounts_dir, vault_key, label, auth_bytes, keyblob, meta)?;
    log_line(&format!("account imported from backup: id={} label={}", meta.id, meta.label))?;
    Ok(meta)
}

/// A materialized plaintext backup, either the real plain directory or a temporary decrypted copy.
pub struct MaterializedBackup {
    inner: MaterializedInner,
}

enum MaterializedInner {
    Plain(PathBuf),
    Temp(PathBuf),
}

impl MaterializedBackup {
    pub fn path(&self) -> &Path {
        match &self.inner {
            MaterializedInner::Plain(p) => p,
            MaterializedInner::Temp(p) => p,
        }
    }
}

impl Drop for MaterializedBackup {
    fn drop(&mut self) {
        if let MaterializedInner::Temp(dir) = &self.inner {
            secure_remove_dir(dir);
        }
    }
}

/// Resolve an account to a plaintext backup directory ready for `install_credential`.
pub fn materialize_account(
    accounts_dir: &Path,
    key: Option<&[u8; 32]>,
    id_or_label: &str,
) -> Result<MaterializedBackup> {
    let meta = find_account(accounts_dir, key, id_or_label)?
        .with_context(|| format!("未找到已保存账号: {id_or_label}"))?;
    if vault_enabled(accounts_dir) {
        let key = key.context("账号库已启用主密码保护，请先解锁")?;
        let (auth, kb) = read_account_raw(accounts_dir, &meta, Some(key))?;
        let tmp = env::temp_dir().join(format!(
            "wb-materialized-{}-{:x}",
            std::process::id(),
            (now_ms() as u64) & 0xffff_ffff
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("auth"))?;
        write_file_atomic(&tmp.join(AUTH_REL), &auth, 3)?;
        if let Some(kb) = kb {
            write_file_atomic(&tmp.join("keyblob"), &kb, 3)?;
        }
        Ok(MaterializedBackup {
            inner: MaterializedInner::Temp(tmp),
        })
    } else {
        Ok(MaterializedBackup {
            inner: MaterializedInner::Plain(account_backup_dir(accounts_dir, &meta.id)),
        })
    }
}

pub fn rename_account(
    accounts_dir: &Path,
    key: Option<&[u8; 32]>,
    id_or_label: &str,
    new_label: &str,
) -> Result<AccountMeta> {
    let new_label = new_label.trim();
    if new_label.is_empty() {
        bail!("账号备注不能为空");
    }
    let key = ensure_unlocked(accounts_dir, key)?;
    let mut index = load_accounts(accounts_dir, key)?;
    let Some(mut meta) = find_account(accounts_dir, key, id_or_label)? else {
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
    if !vault_enabled(accounts_dir) {
        let _ = write_file_atomic(
            &meta_path(accounts_dir, &meta.id),
            serde_json::to_string_pretty(&meta)?.as_bytes(),
            5,
        );
    }
    if let Some(pos) = index.accounts.iter().position(|a| a.id == meta.id) {
        index.accounts[pos] = meta.clone();
    }
    save_accounts(accounts_dir, key, &index)?;
    Ok(meta)
}

pub fn remove_account(
    accounts_dir: &Path,
    key: Option<&[u8; 32]>,
    id_or_label: &str,
) -> Result<AccountMeta> {
    let key = ensure_unlocked(accounts_dir, key)?;
    let mut index = load_accounts(accounts_dir, key)?;
    let Some(meta) = find_account(accounts_dir, key, id_or_label)? else {
        bail!("未找到账号: {id_or_label}");
    };
    let dir = accounts_dir.join(&meta.id);
    if dir.is_dir() {
        secure_remove_dir(&dir);
    }
    index.accounts.retain(|a| a.id != meta.id);
    save_accounts(accounts_dir, key, &index)?;
    log_line(&format!("account removed: id={} label={}", meta.id, meta.label))?;
    Ok(meta)
}

/// Remove every account from the store (keeps vault config, wipes all account data).
pub fn clear_accounts(accounts_dir: &Path, key: Option<&[u8; 32]>) -> Result<usize> {
    let key = ensure_unlocked(accounts_dir, key)?;
    let index = load_accounts(accounts_dir, key)?;
    let count = index.accounts.len();
    for meta in &index.accounts {
        let dir = accounts_dir.join(&meta.id);
        if dir.is_dir() {
            secure_remove_dir(&dir);
        }
    }
    let empty = AccountsIndex::default();
    save_accounts(accounts_dir, key, &empty)?;
    log_line(&format!("account store cleared: {count} accounts"))?;
    Ok(count)
}

// ============================================================
// Packed (encrypted) account library export / import
// ============================================================

pub fn export_pack(
    accounts_dir: &Path,
    out_file: &Path,
    password: &str,
    vault_key: Option<&[u8; 32]>,
) -> Result<usize> {
    if password.chars().count() < 4 {
        bail!("打包密码至少需要 4 个字符");
    }
    let key_opt = ensure_unlocked(accounts_dir, vault_key)?;
    let index = load_accounts(accounts_dir, key_opt)?;
    let mut accounts = Vec::new();
    for meta in &index.accounts {
        let (auth, kb) = read_account_raw(accounts_dir, meta, key_opt)?;
        accounts.push(PackAccount {
            meta: meta.clone(),
            auth: STANDARD.encode(auth),
            keyblob: kb.map(|b| STANDARD.encode(b)),
        });
    }
    let count = accounts.len();
    let data = serde_json::to_vec(&PackData { accounts })?;
    let salt = random_bytes(16)?;
    let key = derive_key(password, &salt, PBKDF2_ITERATIONS);
    let sealed = aes_seal(&key, &data, b"wb-account-pack")?;
    let pack = PackFile {
        format: "WBPK1".to_string(),
        salt: STANDARD.encode(&salt),
        iterations: PBKDF2_ITERATIONS,
        data: sealed,
    };
    write_file_atomic(out_file, serde_json::to_string_pretty(&pack)?.as_bytes(), 5)?;
    log_line(&format!("account pack exported: {} accounts -> {}", count, out_file.display()))?;
    Ok(count)
}

pub fn import_pack(
    pack_file: &Path,
    accounts_dir: &Path,
    password: &str,
    vault_key: Option<&[u8; 32]>,
) -> Result<usize> {
    let raw = fs::read_to_string(pack_file)
        .with_context(|| format!("无法读取打包文件 {}", pack_file.display()))?;
    let pack: PackFile = serde_json::from_str(&raw).context("打包文件格式无效")?;
    if pack.format != "WBPK1" {
        bail!("不支持的打包格式: {}", pack.format);
    }
    let salt = STANDARD.decode(&pack.salt).context("打包文件 salt 无效")?;
    let key = derive_key(password, &salt, pack.iterations);
    let plain = aes_open(&key, &pack.data, b"wb-account-pack")
        .context("打包文件解密失败：密码错误或文件损坏")?;
    let data: PackData = serde_json::from_slice(&plain).context("打包数据格式无效")?;
    ensure_unlocked(accounts_dir, vault_key)?;
    let mut count = 0;
    for item in data.accounts {
        let auth = STANDARD.decode(&item.auth).context("账号数据无效")?;
        let kb = match item.keyblob {
            Some(b) => Some(STANDARD.decode(&b).context("keyblob 数据无效")?),
            None => None,
        };
        let label = if item.meta.label.trim().is_empty() {
            "导入账号".to_string()
        } else {
            item.meta.label.clone()
        };
        store_account_bytes(accounts_dir, vault_key, &label, auth, kb, item.meta)?;
        count += 1;
    }
    log_line(&format!("account pack imported: {} accounts", count))?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_aad, parse_at_rest_key};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("wb-{tag}-{}", now_ms()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_fake_source(dir: &Path) {
        fs::create_dir_all(dir.join("auth")).unwrap();
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("workbuddy-login-backup/auth/workbuddy-desktop.info");
        if sample.is_file() {
            fs::copy(&sample, dir.join("auth/workbuddy-desktop.info")).unwrap();
        } else {
            fs::write(dir.join("auth/workbuddy-desktop.info"), b"{}").unwrap();
        }
        fs::write(dir.join("keyblob"), b"fake-keyblob").unwrap();
    }

    #[test]
    fn vault_roundtrip_and_pack() {
        let root = temp_dir("vault-test");
        let src = root.join("src");
        make_fake_source(&src);
        let store = root.join("store");
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("workbuddy-login-backup/auth/workbuddy-desktop.info");
        if !sample.is_file() {
            let _ = fs::remove_dir_all(&root);
            return;
        }
        let meta = export_account(&src, &store, "测试账号", None, None).unwrap();
        assert!(store.join(&meta.id).join(AUTH_REL).is_file());

        let key = init_vault(&store, "pass1234").unwrap();
        assert!(vault_enabled(&store));
        assert!(store.join(ENC_INDEX_FILE).is_file());
        assert!(!store.join("index.json").exists());
        assert!(!store.join(&meta.id).join(AUTH_REL).exists());
        assert!(store.join(&meta.id).join("auth.enc").is_file());

        assert!(unlock_vault_password(&store, "wrong").is_err());
        let key2 = unlock_vault_password(&store, "pass1234").unwrap();
        assert_eq!(key, key2);
        let list = list_accounts(&store, Some(&key)).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].label, "测试账号");
        let materialized = materialize_account(&store, Some(&key), "测试账号").unwrap();
        assert!(materialized.path().join(AUTH_REL).is_file());
        let mat_path = materialized.path().to_path_buf();
        drop(materialized);
        assert!(!mat_path.exists());

        // Pack export/import
        let pack = root.join("accounts.wbpk");
        assert_eq!(export_pack(&store, &pack, "packpass", Some(&key)).unwrap(), 1);
        let store2 = root.join("store2");
        let key_b = init_vault(&store2, "otherpass").unwrap();
        assert_eq!(import_pack(&pack, &store2, "packpass", Some(&key_b)).unwrap(), 1);
        assert_eq!(list_accounts(&store2, Some(&key_b)).unwrap().len(), 1);
        assert!(import_pack(&pack, &store2, "wrong", Some(&key_b)).is_err());

        // Change password
        let new_key = change_vault_password(&store, &key, "newpass").unwrap();
        assert!(unlock_vault_password(&store, "pass1234").is_err());
        assert_eq!(unlock_vault_password(&store, "newpass").unwrap(), new_key);
        assert_eq!(list_accounts(&store, Some(&new_key)).unwrap().len(), 1);

        // Disable vault
        disable_vault(&store, &new_key).unwrap();
        assert!(!vault_enabled(&store));
        assert_eq!(list_accounts(&store, None).unwrap().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_remove_and_clear() {
        let root = temp_dir("acct-test");
        let src = root.join("src");
        make_fake_source(&src);
        let store = root.join("store");
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("workbuddy-login-backup/auth/workbuddy-desktop.info");
        if !sample.is_file() {
            let _ = fs::remove_dir_all(&root);
            return;
        }
        export_account(&src, &store, "账号A", None, None).unwrap();
        export_account(&src, &store, "账号B", None, None).unwrap();
        let renamed = rename_account(&store, None, "账号A", "新名字").unwrap();
        assert_eq!(renamed.label, "新名字");
        assert_eq!(list_accounts(&store, None).unwrap().len(), 2);
        remove_account(&store, None, "账号B").unwrap();
        assert_eq!(list_accounts(&store, None).unwrap().len(), 1);
        assert_eq!(clear_accounts(&store, None).unwrap(), 1);
        assert!(list_accounts(&store, None).unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_write_and_timestamp() {
        let root = temp_dir("atomic-test");
        let file = root.join("a.txt");
        write_file_atomic(&file, b"one", 3).unwrap();
        write_file_atomic(&file, b"two", 3).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        assert!(format_timestamp(0).starts_with("19700101"));
        let _ = fs::remove_dir_all(&root);
        let _ = parse_at_rest_key("Sik9U5aXhCdwTVEwsEySDOmDoB9r9ntFxHF1fst9LQI=").unwrap();
        let _ = build_aad("9127dea1b44020a7", 1, false);
    }
}
