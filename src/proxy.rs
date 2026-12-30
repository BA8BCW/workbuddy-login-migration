// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// Local authenticated reverse proxy.
//
// 1. Protocol translation endpoints (for other AI software):
//    - OpenAI compatible: GET /v1/models, POST /v1/chat/completions
//    - Anthropic compatible: POST /v1/messages
//    The upstream only accepts streaming chat requests (stream=true); non-stream
//    clients are aggregated from SSE, and Anthropic requests/responses are
//    translated to/from the OpenAI chat.completions shape.
// 2. Pass-through proxy for every other path (e.g. /v2/...): injects the
//    WorkBuddy login token and WorkBuddy-style headers and relays the response.
//
// Credentials can come from a local WorkBuddy config file, saved account files
// (auto-reloading after the desktop app refreshes the token, rotating between
// accounts on demand), or tokens already decrypted in memory (encrypted vault).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tiny_http::{Header, Request, Response, Server, StatusCode};

use crate::accounts::{account_auth_bytes, update_account_auth, write_file_atomic};
use crate::{
    account_auth_path, build_aad, decrypt_auth_file, decrypt_value, default_accounts_dir,
    default_config_dir, find_account, inspect_auth, jwt_summary, list_accounts, log_line,
    materialize_account, now_ms, parse_at_rest_key, read_json, AUTH_REL,
};

/// Reserved local path prefix for proxy control endpoints.
pub const PROXY_CONTROL_PREFIX: &str = "/__workbuddy";
/// Default upstream origin for the WorkBuddy / CodeBuddy API.
pub const DEFAULT_PROXY_UPSTREAM: &str = "https://copilot.tencent.com";
/// Default local listen address.
pub const DEFAULT_PROXY_LISTEN: &str = "127.0.0.1:8787";
/// WorkBuddy desktop client version used for the default request headers.
pub const WORKBUDDY_CLIENT_VERSION: &str = "5.5.4";
/// Bundled CLI version used for the default WorkBuddy User-Agent.
pub const WORKBUDDY_CLI_VERSION: &str = "2.137.1";

/// Default chat-completions URL used by earlier builds of the protocol proxy.
pub const DEFAULT_UPSTREAM: &str = "https://copilot.tencent.com/v2/chat/completions";
/// Default model used when a client requests an unknown model.
pub const DEFAULT_MODEL: &str = "deepseek-v4.1-flash";
/// Legacy default port.
pub const DEFAULT_PORT: u16 = 8787;

#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub max_input: Option<u64>,
    pub max_output: Option<u64>,
    pub vendor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TokenInfo {
    pub access_token: String,
    pub uid: String,
    pub nickname: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub refresh_token: Option<String>,
    pub refresh_expires_at_ms: Option<u64>,
    pub domain: Option<String>,
}

/// An access token already decrypted in memory (for example from an encrypted
/// account vault unlocked by the GUI or CLI).
#[derive(Debug, Clone)]
pub struct InlineCredential {
    pub label: String,
    pub access_token: String,
    pub uid: String,
    pub enterprise_id: Option<String>,
    pub domain: Option<String>,
    pub expires_at: Option<u64>,
    pub refresh_token: Option<String>,
    pub refresh_expires_at: Option<u64>,
    /// Saved-account id when this credential came from the account store, so a
    /// refreshed token can be persisted back to the vault.
    pub account_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProxyConfig {
    /// Local listen address, e.g. `127.0.0.1:8787`.
    pub listen: String,
    /// Upstream origin (may include a base path), e.g. `https://copilot.tencent.com`.
    pub upstream: String,
    /// Base64 at-rest key used to decrypt the login credential.
    pub key: String,
    /// Credential files to inject.
    pub targets: Vec<ProxyAuthTarget>,
    /// Credentials already decrypted in memory (used for encrypted account vaults).
    pub inline_credentials: Vec<InlineCredential>,
    /// Rotate over all credentials round-robin (multi-account mode).
    pub rotate: bool,
    /// Optional local access key clients must present.
    pub api_key: Option<String>,
    /// Header clients use to present the local access key.
    pub api_key_header: String,
    /// Prefix expected before the local access key (default `Bearer `).
    pub api_key_prefix: String,
    /// Upstream header that receives the WorkBuddy access token.
    pub auth_header: String,
    /// Prefix for the upstream auth header (default `Bearer `).
    pub auth_prefix: String,
    /// Header profile.
    pub profile: ProxyProfile,
    /// Account region, selects default Origin/Referer and domain headers.
    pub region: ProxyRegion,
    /// Extra headers added to every upstream request (`--header "Name: Value"`).
    pub extra_headers: Vec<(String, String)>,
    /// Idle/read timeout for upstream requests in seconds.
    pub read_timeout_secs: u64,
    /// Upstream connect timeout in seconds.
    pub connect_timeout_secs: u64,
    /// Maximum accepted request body size.
    pub max_body_bytes: usize,
    /// Add permissive CORS headers and answer OPTIONS preflight locally.
    pub cors: bool,
    /// Log every request line to stdout/log file.
    pub verbose: bool,
    /// Model used when a client requests an unknown model name.
    pub default_model: String,
    /// Models exposed by `GET /v1/models`.
    pub models: Vec<ModelInfo>,
    /// Optional override for the token refresh endpoint
    /// (defaults to `https://<auth.domain>/v2/plugin/auth/token/refresh`).
    pub refresh_endpoint: Option<String>,
    /// Account store directory for persisting refreshed vault credentials.
    pub accounts_dir: Option<PathBuf>,
    /// Unlocked vault key, used to write refreshed credentials back to the
    /// encrypted account store.
    pub vault_key: Option<[u8; 32]>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            listen: DEFAULT_PROXY_LISTEN.to_string(),
            upstream: DEFAULT_PROXY_UPSTREAM.to_string(),
            key: String::new(),
            targets: Vec::new(),
            inline_credentials: Vec::new(),
            rotate: false,
            api_key: None,
            api_key_header: "Authorization".to_string(),
            api_key_prefix: "Bearer ".to_string(),
            auth_header: "Authorization".to_string(),
            auth_prefix: "Bearer ".to_string(),
            profile: ProxyProfile::WorkBuddy,
            region: ProxyRegion::Cn,
            extra_headers: Vec::new(),
            read_timeout_secs: 900,
            connect_timeout_secs: 15,
            max_body_bytes: 64 * 1024 * 1024,
            cors: true,
            verbose: false,
            default_model: DEFAULT_MODEL.to_string(),
            models: load_product_models(),
            refresh_endpoint: None,
            accounts_dir: None,
            vault_key: None,
        }
    }
}

impl ProxyConfig {
    /// Convenience constructor: a single credential held in memory.
    pub fn new(access_token: String, uid: String) -> Self {
        let mut cfg = Self::default();
        cfg.inline_credentials.push(InlineCredential {
            label: "inline".to_string(),
            access_token,
            uid,
            enterprise_id: None,
            domain: None,
            expires_at: None,
            refresh_token: None,
            refresh_expires_at: None,
            account_id: None,
        });
        cfg
    }

    /// Base URL clients should use (without the `/v1` suffix).
    pub fn base_url(&self) -> String {
        let listen = self.listen.trim();
        let listen = if let Some(rest) = listen.strip_prefix("0.0.0.0:") {
            format!("127.0.0.1:{rest}")
        } else if let Some(rest) = listen.strip_prefix("[::]:") {
            format!("[::1]:{rest}")
        } else {
            listen.to_string()
        };
        format!("http://{listen}")
    }

    /// OpenAI-compatible base URL (ends with `/v1`).
    pub fn endpoint(&self) -> String {
        format!("{}/v1", self.base_url())
    }

    /// Validate static configuration before binding the listener.
    pub fn validate(&self) -> Result<()> {
        if self.upstream.trim().is_empty() {
            bail!("上游地址不能为空");
        }
        let upstream = self.upstream.trim();
        let lower = upstream.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            bail!("上游地址必须以 http:// 或 https:// 开头: {upstream}");
        }
        if upstream.contains(char::is_whitespace) {
            bail!("上游地址不能包含空白字符: {upstream}");
        }
        if self.listen.trim().is_empty() {
            bail!("监听地址不能为空");
        }
        if self.targets.is_empty() && self.inline_credentials.is_empty() {
            bail!("没有可用的登录凭据来源");
        }
        if self.key.trim().is_empty() {
            bail!("缺少 at-rest 密钥：请传 --key <base64> 或设置 WORKBUDDY_AT_REST_KEY");
        }
        if self.api_key_header.trim().is_empty() || self.auth_header.trim().is_empty() {
            bail!("请求头名称不能为空");
        }
        if self.max_body_bytes == 0 {
            bail!("max_body_bytes 必须大于 0");
        }
        if self.read_timeout_secs == 0 || self.connect_timeout_secs == 0 {
            bail!("超时时间必须大于 0");
        }
        for (name, value) in &self.extra_headers {
            validate_header_line(name, value)?;
        }
        validate_header_line(&self.auth_header, "x")?;
        validate_header_line(&self.api_key_header, "x")?;
        if let Some(key) = &self.api_key {
            if key.is_empty() {
                bail!("--api-key 不能为空字符串");
            }
            validate_header_line(&self.api_key_header, key)?;
            let probe = format!("{}{}", self.api_key_prefix, key);
            validate_header_line(&self.api_key_header, &probe)?;
        }
        // Parsing the key here gives an early, clear error for a malformed value.
        parse_at_rest_key(&self.key)?;
        Ok(())
    }

    /// Parse a `Name: Value` header argument.
    pub fn parse_extra_header(raw: &str) -> Result<(String, String)> {
        let (name, value) = raw
            .split_once(':')
            .with_context(|| format!("请求头格式应为 \"Name: Value\": {raw}"))?;
        let name = name.trim();
        let value = value.trim();
        validate_header_line(name, value)?;
        if name.is_empty() {
            bail!("请求头名称不能为空: {raw}");
        }
        Ok((name.to_string(), value.to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyProfile {
    /// Inject the extra headers used by the official WorkBuddy desktop client.
    WorkBuddy,
    /// Only inject the Authorization header (and optional X-User-Id).
    Generic,
}

impl ProxyProfile {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "workbuddy" | "wb" => Ok(Self::WorkBuddy),
            "generic" | "none" | "plain" => Ok(Self::Generic),
            other => bail!("未知的反代配置档: {other}（可选 workbuddy / generic）"),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WorkBuddy => "workbuddy",
            Self::Generic => "generic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyRegion {
    Cn,
    Global,
}

impl ProxyRegion {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cn" | "china" | "zh" => Ok(Self::Cn),
            "global" | "intl" | "international" | "ai" => Ok(Self::Global),
            other => bail!("未知的区域: {other}（可选 cn / global）"),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Global => "global",
        }
    }
}

/// Where the proxy should read the login credential from.
#[derive(Debug, Clone)]
pub enum ProxyCredentialSource {
    /// The current local WorkBuddy login (or a custom config dir).
    Local {
        config_dir: Option<PathBuf>,
        kind: String,
    },
    /// One saved account from the multi-account store.
    Account {
        accounts_dir: Option<PathBuf>,
        account: String,
    },
    /// All saved accounts, used round-robin (multi-account rotation).
    AllAccounts { accounts_dir: Option<PathBuf> },
}

/// A credential file the proxy can inject.
#[derive(Debug, Clone)]
pub struct ProxyAuthTarget {
    pub label: String,
    pub auth_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ResolvedProxyTargets {
    pub targets: Vec<ProxyAuthTarget>,
    pub rotate: bool,
}

/// Resolve the credential source into concrete auth file paths.
pub fn resolve_proxy_targets(source: &ProxyCredentialSource) -> Result<ResolvedProxyTargets> {
    match source {
        ProxyCredentialSource::Local { config_dir, kind } => {
            let dir = config_dir
                .clone()
                .unwrap_or_else(|| default_config_dir(kind));
            let auth_path = dir.join(AUTH_REL);
            if !auth_path.is_file() {
                bail!(
                    "未找到本机登录文件: {}\n请先登录 WorkBuddy，或用 --account 指定账号库中的账号。",
                    auth_path.display()
                );
            }
            Ok(ResolvedProxyTargets {
                targets: vec![ProxyAuthTarget {
                    label: "本机登录".to_string(),
                    auth_path,
                }],
                rotate: false,
            })
        }
        ProxyCredentialSource::Account {
            accounts_dir,
            account,
        } => {
            let dir = accounts_dir.clone().unwrap_or_else(default_accounts_dir);
            let meta = find_account(&dir, None, account)?
                .with_context(|| format!("未找到已保存账号: {account}（账号库: {}）", dir.display()))?;
            let auth_path = account_auth_path(&dir, &meta.id);
            if !auth_path.is_file() {
                bail!("账号 {} 的登录文件不存在: {}", meta.label, auth_path.display());
            }
            Ok(ResolvedProxyTargets {
                targets: vec![ProxyAuthTarget {
                    label: meta.label,
                    auth_path,
                }],
                rotate: false,
            })
        }
        ProxyCredentialSource::AllAccounts { accounts_dir } => {
            let dir = accounts_dir.clone().unwrap_or_else(default_accounts_dir);
            let accounts = list_accounts(&dir, None)?;
            if accounts.is_empty() {
                bail!(
                    "账号库为空: {}\n请先运行 `workbuddy-migrate accounts export --label <备注>` 保存账号。",
                    dir.display()
                );
            }
            let mut targets = Vec::new();
            for meta in accounts {
                let auth_path = account_auth_path(&dir, &meta.id);
                if auth_path.is_file() {
                    targets.push(ProxyAuthTarget {
                        label: meta.label,
                        auth_path,
                    });
                }
            }
            if targets.is_empty() {
                bail!("账号库中没有可用的登录文件: {}", dir.display());
            }
            let rotate = targets.len() > 1;
            Ok(ResolvedProxyTargets { targets, rotate })
        }
    }
}

fn validate_header_line(name: &str, value: &str) -> Result<()> {
    if name.is_empty() {
        bail!("请求头名称不能为空");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
    {
        bail!("请求头名称包含非法字符: {name}");
    }
    if value.contains(['\r', '\n']) {
        bail!("请求头 {name} 的值包含换行符");
    }
    Ok(())
}

/// Read enabled model definitions from WorkBuddy's product snapshot.
pub fn load_product_models() -> Vec<ModelInfo> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let dir = crate::home_dir().join(".workbuddy/product-snapshots");
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                let m = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                files.push((m, p));
            }
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<ModelInfo> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, file) in files {
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(models) = value.get("models").and_then(Value::as_array) else { continue };
        for m in models {
            if m.get("disabled").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(id) = m.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            if id.contains("image") || id.contains("video") || id == "wb-lite" {
                continue;
            }
            if !seen.insert(id.to_string()) {
                continue;
            }
            out.push(ModelInfo {
                id: id.to_string(),
                name: m
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_string(),
                max_input: m.get("maxInputTokens").and_then(Value::as_u64),
                max_output: m.get("maxOutputTokens").and_then(Value::as_u64),
                vendor: m.get("vendor").and_then(Value::as_str).map(str::to_string),
            });
        }
        if !out.is_empty() {
            break;
        }
    }
    if out.is_empty() {
        for (id, name) in [
            ("deepseek-v4.1-flash", "DeepSeek-V4.1-Flash"),
            ("deepseek-v4-pro", "DeepSeek-V4-Pro"),
            ("glm-5.4", "GLM-5.4"),
            ("kimi-k3.2-flash", "Kimi-K3.2-Flash"),
            ("minimax-m4", "MiniMax-M4"),
            ("qwen4-max", "Qwen4-Max"),
            ("hy4.1-flash", "Hy4.1 flash"),
        ] {
            out.push(ModelInfo {
                id: id.to_string(),
                name: name.to_string(),
                max_input: None,
                max_output: None,
                vendor: None,
            });
        }
    }
    out
}

/// Load the access token and account info from a live WorkBuddy config directory.
pub fn load_live_token(config_dir: &Path, at_rest_key: &str) -> Result<TokenInfo> {
    let auth_path = config_dir.join(AUTH_REL);
    if !auth_path.is_file() {
        bail!(
            "找不到登录文件: {}\n请先在本机登录 WorkBuddy。",
            auth_path.display()
        );
    }
    let value = decrypt_auth_file(&auth_path, at_rest_key)?;
    token_from_decrypted(&value)
}

/// Load the access token from a saved account (supports encrypted account stores).
pub fn load_account_token(
    accounts_dir: &Path,
    vault_key: Option<&[u8; 32]>,
    account: &str,
    at_rest_key: &str,
) -> Result<TokenInfo> {
    let materialized = materialize_account(accounts_dir, vault_key, account)?;
    let auth_path = materialized.path().join(AUTH_REL);
    let value = decrypt_auth_file(&auth_path, at_rest_key)?;
    token_from_decrypted(&value)
}

fn token_from_decrypted(value: &Value) -> Result<TokenInfo> {
    let access_token = value
        .pointer("/auth/accessToken")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .context("登录文件缺少 accessToken")?
        .to_string();
    let uid = value
        .pointer("/account/uid")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let nickname = value
        .pointer("/account/nickname")
        .and_then(Value::as_str)
        .map(str::to_string);
    let expires_at_ms = value
        .pointer("/auth/expiresAt")
        .and_then(Value::as_u64)
        .or_else(|| value.pointer("/auth/expiresAt").and_then(Value::as_f64).map(|f| f as u64));
    let refresh_token = value
        .pointer("/auth/refreshToken")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let refresh_expires_at_ms = value
        .pointer("/auth/refreshExpiresAt")
        .and_then(Value::as_u64)
        .or_else(|| {
            value
                .pointer("/auth/refreshExpiresAt")
                .and_then(Value::as_f64)
                .map(|f| f as u64)
        });
    let domain = value
        .pointer("/auth/domain")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    Ok(TokenInfo {
        access_token,
        uid,
        nickname,
        expires_at_ms,
        refresh_token,
        refresh_expires_at_ms,
        domain,
    })
}

#[derive(Debug, Clone)]
struct CachedCredential {
    mtime: Option<SystemTime>,
    len: u64,
    access_token: String,
    uid: Option<String>,
    enterprise_id: Option<String>,
    domain: Option<String>,
    expires_at: Option<u64>,
    refresh_token: Option<String>,
    refresh_expires_at: Option<u64>,
    key_id: String,
    loaded_at_ms: u128,
}

struct TokenCache {
    key: [u8; 32],
    key_id: String,
    entries: Mutex<HashMap<PathBuf, CachedCredential>>,
}

impl TokenCache {
    fn new(key_b64: &str) -> Result<Self> {
        let (key, key_id) = parse_at_rest_key(key_b64)?;
        Ok(Self {
            key,
            key_id,
            entries: Mutex::new(HashMap::new()),
        })
    }

    /// Load and decrypt a credential. When `force` is false the cached entry is
    /// reused as long as the auth file's mtime and size are unchanged, so a
    /// token refreshed by the WorkBuddy desktop app becomes visible here
    /// without restarting the proxy.
    fn load(&self, path: &Path, force: bool) -> Result<CachedCredential> {
        let meta = fs::metadata(path)
            .with_context(|| format!("无法读取登录文件: {}", path.display()))?;
        let mtime = meta.modified().ok();
        let len = meta.len();

        if !force {
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = entries.get(path) {
                if hit.mtime == mtime && hit.len == len && hit.key_id == self.key_id {
                    return Ok(hit.clone());
                }
            }
        }

        let value = read_json(path)?;
        let info = inspect_auth(&value)?;
        if info.key_id.as_deref() != Some(self.key_id.as_str()) {
            bail!(
                "密钥不匹配: 登录文件 keyId={}, 提供密钥 keyId={}",
                info.key_id.as_deref().unwrap_or("?"),
                self.key_id
            );
        }
        let mut decrypted = value.clone();
        decrypt_value(&mut decrypted, &self.key, &self.key_id)
            .with_context(|| format!("解密登录文件失败: {}", path.display()))?;
        let access_token = decrypted
            .pointer("/auth/accessToken")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .context("登录文件里没有可用的 accessToken（密钥错误或字段缺失）")?
            .to_string();
        let uid = decrypted
            .pointer("/account/uid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| info.uid.clone());
        let enterprise_id = first_string_pointer(
            &decrypted,
            &[
                "/auth/enterpriseId",
                "/account/enterpriseId",
                "/enterprise/enterpriseId",
                "/auth/enterprise_id",
            ],
        );
        let domain = first_string_pointer(
            &decrypted,
            &["/auth/domain", "/account/domain", "/auth/regionDomain"],
        );
        let expires_at = info
            .expires_at_ms
            .or_else(|| jwt_exp_ms(&access_token));
        let refresh_token = decrypted
            .pointer("/auth/refreshToken")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let refresh_expires_at = decrypted
            .pointer("/auth/refreshExpiresAt")
            .and_then(Value::as_u64)
            .or_else(|| {
                decrypted
                    .pointer("/auth/refreshExpiresAt")
                    .and_then(Value::as_f64)
                    .map(|f| f as u64)
            });

        let cred = CachedCredential {
            mtime,
            len,
            access_token,
            uid,
            enterprise_id,
            domain,
            expires_at,
            refresh_token,
            refresh_expires_at,
            key_id: self.key_id.clone(),
            loaded_at_ms: now_ms(),
        };

        if credential_expired(&cred) {
            let _ = log_line(&format!(
                "proxy: access token for {} is already expired (expiresAt={})",
                path.display(),
                cred.expires_at.unwrap_or(0)
            ));
        }

        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.insert(path.to_path_buf(), cred.clone());
        Ok(cred)
    }
}

fn first_string_pointer(value: &Value, pointers: &[&str]) -> Option<String> {
    for pointer in pointers {
        if let Some(s) = value.pointer(pointer).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s.trim().to_string());
            }
        }
    }
    None
}

fn jwt_exp_ms(token: &str) -> Option<u64> {
    let (payload, _) = jwt_summary(token)?;
    payload
        .get("exp")
        .and_then(Value::as_u64)
        .map(|secs| secs.saturating_mul(1000))
}

fn credential_expired(cred: &CachedCredential) -> bool {
    cred.expires_at
        .map(|exp| u128::from(exp) <= now_ms())
        .unwrap_or(false)
}

fn credential_expiring(cred: &CachedCredential) -> bool {
    cred.expires_at
        .map(|exp| u128::from(exp) <= now_ms().saturating_add(5 * 60 * 1000))
        .unwrap_or(false)
}

fn refresh_token_usable(cred: &CachedCredential) -> bool {
    cred.refresh_token
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        && cred
            .refresh_expires_at
            .map(|exp| u128::from(exp) > now_ms())
            .unwrap_or(true)
}

fn encrypt_auth_field(key: &[u8; 32], key_id: &str, plaintext: &str) -> Result<Value> {
    let mut nonce_bytes = [0u8; 12];
    getrandom::getrandom(&mut nonce_bytes)
        .map_err(|err| anyhow::anyhow!("生成随机 nonce 失败: {err}"))?;
    let aad = build_aad(key_id, 1, false);
    let cipher = Aes256Gcm::new_from_slice(key).context("无效的 AES 密钥")?;
    let mut ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext.as_bytes(),
                aad: &aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("加密登录凭据失败"))?;
    if ciphertext.len() < 16 {
        bail!("加密结果长度异常");
    }
    let tag = ciphertext.split_off(ciphertext.len() - 16);
    let envelope = json!({
        "suite": 1,
        "keyId": key_id,
        "nonce": STANDARD.encode(nonce_bytes),
        "authTag": STANDARD.encode(tag),
        "ciphertext": STANDARD.encode(ciphertext),
    });
    let envelope_text = STANDARD.encode(serde_json::to_vec(&envelope)?);
    Ok(json!({"$wbEncrypted": 1, "envelope": envelope_text}))
}

fn merge_auth_after_refresh(old_auth: &Value, data: &Value) -> Result<Value> {
    let mut auth = old_auth.as_object().cloned().unwrap_or_default();
    if let Some(obj) = data.as_object() {
        for (key, value) in obj {
            if !value.is_null() {
                auth.insert(key.clone(), value.clone());
            }
        }
    }
    let now = now_ms() as u64;
    auth.insert("lastRefreshTime".to_string(), json!(now));
    // A refresh response usually carries `expiresIn` instead of an absolute
    // `expiresAt`. Recompute the absolute timestamp from the fresh relative
    // value, otherwise the stale old `expiresAt` would be kept forever.
    let fresh_expires_at = data.get("expiresAt").and_then(Value::as_u64);
    if let Some(exp) = fresh_expires_at {
        auth.insert("expiresAt".to_string(), json!(exp));
    } else if let Some(secs) = data.get("expiresIn").and_then(Value::as_u64) {
        auth.insert(
            "expiresAt".to_string(),
            json!(now.saturating_add(secs.saturating_mul(1000))),
        );
    }
    let fresh_refresh_expires_at = data.get("refreshExpiresAt").and_then(Value::as_u64);
    if let Some(exp) = fresh_refresh_expires_at {
        auth.insert("refreshExpiresAt".to_string(), json!(exp));
    } else if let Some(secs) = data.get("refreshExpiresIn").and_then(Value::as_u64) {
        auth.insert(
            "refreshExpiresAt".to_string(),
            json!(now.saturating_add(secs.saturating_mul(1000))),
        );
    }
    for field in ["accessToken", "refreshToken"] {
        if auth
            .get(field)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .is_none()
        {
            bail!("刷新令牌响应缺少 {field}");
        }
    }
    Ok(Value::Object(auth))
}

#[derive(Default)]
struct Counters {
    total: AtomicU64,
    forwarded: AtomicU64,
    errors: AtomicU64,
    unauthorized: AtomicU64,
    retries: AtomicU64,
}

struct ProxyState {
    config: ProxyConfig,
    agent: ureq::Agent,
    cache: TokenCache,
    inline_current: Mutex<Vec<InlineCredential>>,
    refresh_lock: Mutex<()>,
    refresh_failures: Mutex<HashMap<String, (u128, String)>>,
    cursor: AtomicUsize,
    counters: Counters,
    started_at_ms: u128,
    expired_warned: Mutex<HashSet<String>>,
}

impl ProxyState {
    fn new(config: ProxyConfig) -> Result<Self> {
        config.validate()?;
        let cache = TokenCache::new(&config.key)?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(config.connect_timeout_secs))
            .timeout_read(Duration::from_secs(config.read_timeout_secs))
            .timeout_write(Duration::from_secs(60))
            .redirects(0)
            .build();
        let inline_current = Mutex::new(config.inline_credentials.clone());
        Ok(Self {
            config,
            agent,
            cache,
            inline_current,
            refresh_lock: Mutex::new(()),
            refresh_failures: Mutex::new(HashMap::new()),
            cursor: AtomicUsize::new(0),
            counters: Counters::default(),
            started_at_ms: now_ms(),
            expired_warned: Mutex::new(HashSet::new()),
        })
    }

    fn slot_count(&self) -> usize {
        self.config.targets.len() + self.config.inline_credentials.len()
    }

    fn slot_label(&self, index: usize) -> &str {
        let files = self.config.targets.len();
        if index < files {
            &self.config.targets[index].label
        } else {
            self.config
                .inline_credentials
                .get(index - files)
                .map(|c| c.label.as_str())
                .unwrap_or("inline")
        }
    }

    /// Load a credential by slot index (file targets first, then inline ones).
    fn load_slot(&self, index: usize, force: bool) -> Result<CachedCredential> {
        let files = self.config.targets.len();
        if index < files {
            self.cache.load(&self.config.targets[index].auth_path, force)
        } else {
            let list = self
                .inline_current
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let inline = list
                .get(index - files)
                .context("内部错误：凭据槽位越界")?;
            if inline.access_token.trim().is_empty() {
                bail!("账号「{}」的 accessToken 为空", inline.label);
            }
            Ok(CachedCredential {
                mtime: None,
                len: 0,
                access_token: inline.access_token.clone(),
                uid: if inline.uid.is_empty() {
                    None
                } else {
                    Some(inline.uid.clone())
                },
                enterprise_id: inline.enterprise_id.clone(),
                domain: inline.domain.clone(),
                expires_at: inline.expires_at,
                refresh_token: inline.refresh_token.clone(),
                refresh_expires_at: inline.refresh_expires_at,
                key_id: self.cache.key_id.clone(),
                loaded_at_ms: now_ms(),
            })
        }
    }

    /// Load a credential and proactively refresh it when the access token is
    /// about to expire and a refresh token is available.
    fn load_slot_fresh(&self, index: usize) -> Result<CachedCredential> {
        let cred = self.load_slot(index, false)?;
        Ok(self.maybe_refresh(index, cred))
    }

    fn maybe_refresh(&self, index: usize, cred: CachedCredential) -> CachedCredential {
        if !credential_expiring(&cred) || !refresh_token_usable(&cred) {
            return cred;
        }
        let key = index.to_string();
        {
            let failures = self
                .refresh_failures
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((at, _)) = failures.get(&key) {
                if now_ms().saturating_sub(*at) < 15_000 {
                    return cred;
                }
            }
        }
        match self.refresh_slot(index, &cred.access_token) {
            Ok(updated) => {
                self.refresh_failures
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&key);
                updated
            }
            Err(err) => {
                let message = format!("{err:#}");
                let mut failures = self
                    .refresh_failures
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let first = failures
                    .insert(key, (now_ms(), message.clone()))
                    .is_none();
                drop(failures);
                if first {
                    let _ = log_line(&format!(
                        "proxy: proactive token refresh for {} failed: {message}",
                        self.slot_label(index)
                    ));
                }
                cred
            }
        }
    }

    /// After an upstream 401, decide how to retry:
    /// 1. reuse the same slot if its auth file was refreshed externally,
    /// 2. refresh the token ourselves via the WorkBuddy refresh endpoint,
    /// 3. rotate to the next account when `rotate` is enabled.
    fn recent_refresh_failure(&self, index: usize) -> Option<String> {
        let failures = self
            .refresh_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        failures.get(&index.to_string()).and_then(|(at, message)| {
            if now_ms().saturating_sub(*at) < 15_000 {
                Some(message.clone())
            } else {
                None
            }
        })
    }

    fn prepare_retry_after_401(&self, index: usize, cred: &CachedCredential) -> Option<usize> {
        let label = self.slot_label(index).to_string();

        // 1. Re-read the same slot and check for an externally refreshed token.
        let mut refreshed = false;
        match self.load_slot(index, true) {
            Ok(newer) if newer.access_token != cred.access_token => {
                let _ = log_line(&format!(
                    "proxy: credential for {label} changed externally; retrying with the new token"
                ));
                refreshed = true;
            }
            Ok(_) => {}
            Err(err) => {
                let _ = log_line(&format!(
                    "proxy: reloading credential for {label} after 401 failed: {err:#}"
                ));
            }
        }
        if !refreshed {
            // 2. Ask the auth service for a new token (works without WorkBuddy
            //    desktop running as long as the refresh token is still valid).
            //    A recent failure suppresses repeated calls to the auth service.
            if let Some(previous) = self.recent_refresh_failure(index) {
                let _ = log_line(&format!(
                    "proxy: skipping token refresh for {label} after recent failure: {previous}"
                ));
            } else {
                match self.refresh_slot(index, &cred.access_token) {
                    Ok(newer) if newer.access_token != cred.access_token => {
                        let _ = log_line(&format!(
                            "proxy: auto-refreshed token for {label} after 401; retrying"
                        ));
                        self.refresh_failures
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&index.to_string());
                        refreshed = true;
                    }
                    Ok(_) => {
                        let _ = log_line(&format!(
                            "proxy: refresh for {label} returned the same access token"
                        ));
                    }
                    Err(err) => {
                        let message = format!("{err:#}");
                        let _ = log_line(&format!(
                            "proxy: auto-refresh after 401 for {label} failed: {message}; please sign in to WorkBuddy again if this persists"
                        ));
                        self.refresh_failures
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(index.to_string(), (now_ms(), message));
                    }
                }
            }
        }
        if refreshed {
            return Some(index);
        }

        // 3. Multi-account rotation: let the caller try the next account.
        if self.config.rotate && self.slot_count() > 1 {
            let next = self.next_index(index);
            if next != index {
                return Some(next);
            }
        }
        None
    }

    fn refresh_domain(&self, cred_domain: Option<&str>) -> String {
        if let Some(domain) = cred_domain.map(str::trim).filter(|s| !s.is_empty()) {
            return domain.to_string();
        }
        match self.config.region {
            ProxyRegion::Cn => "www.workbuddy.cn".to_string(),
            ProxyRegion::Global => "www.workbuddy.ai".to_string(),
        }
    }

    fn refresh_url(&self, domain: &str) -> String {
        if let Some(url) = self
            .config
            .refresh_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return url.to_string();
        }
        if domain.starts_with("http://") || domain.starts_with("https://") {
            format!(
                "{}/v2/plugin/auth/token/refresh",
                domain.trim_end_matches('/')
            )
        } else {
            format!("https://{domain}/v2/plugin/auth/token/refresh")
        }
    }

    fn request_token_refresh(
        &self,
        url: &str,
        header_domain: &str,
        refresh_token: &str,
    ) -> Result<Value> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(self.config.connect_timeout_secs.min(30)))
            .timeout_read(Duration::from_secs(self.config.read_timeout_secs.min(60)))
            .timeout_write(Duration::from_secs(30))
            .redirects(0)
            .build();
        let result = agent
            .post(url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .set("X-Domain", header_domain)
            .set("X-Refresh-Token", refresh_token)
            .set("X-Auth-Refresh-Source", "plugin")
            .set(
                "User-Agent",
                &format!("WorkBuddy/{}", WORKBUDDY_CLIENT_VERSION),
            )
            .send_string("{}");
        let resp = match result {
            Ok(resp) => resp,
            Err(ureq::Error::Status(_, resp)) => resp,
            Err(err) => bail!("刷新令牌请求失败: {err}"),
        };
        let status = resp.status();
        let text = resp.into_string().unwrap_or_default();
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let api_message = || -> String {
            value
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(300)
                .collect::<String>()
        };
        if status >= 400 {
            let msg = api_message();
            if msg.is_empty() {
                bail!("刷新令牌失败: HTTP {status}");
            }
            bail!("刷新令牌失败: HTTP {status}: {msg}");
        }
        if value.is_null() {
            bail!("刷新令牌响应不是有效 JSON");
        }
        if let Some(code) = value.get("code").and_then(Value::as_i64) {
            if code != 0 {
                let msg = api_message();
                if msg.is_empty() {
                    bail!("刷新令牌失败: code {code}");
                }
                bail!("刷新令牌失败: code {code}: {msg}");
            }
        }
        let data = value
            .get("data")
            .filter(|v| v.is_object())
            .context("刷新令牌响应缺少 data")?;
        if data
            .get("accessToken")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .is_none()
        {
            bail!("刷新令牌响应缺少 accessToken");
        }
        Ok(data.clone())
    }

    /// Refresh the credential in a slot and persist it (auth file or in-memory
    /// inline credential). Only one refresh runs at a time to avoid rotating
    /// the same refresh token concurrently.
    fn refresh_slot(&self, index: usize, stale_access_token: &str) -> Result<CachedCredential> {
        let _guard = self.refresh_lock.lock().unwrap_or_else(|e| e.into_inner());
        let files = self.config.targets.len();
        if index < files {
            let path = self.config.targets[index].auth_path.clone();
            let label = self.config.targets[index].label.clone();

            let current = self.load_slot(index, true)?;
            if current.access_token != stale_access_token && !credential_expiring(&current) {
                return Ok(current);
            }
            let refresh_token = current
                .refresh_token
                .clone()
                .filter(|s| !s.trim().is_empty())
                .with_context(|| {
                    format!(
                        "账号「{label}」登录凭据中没有 refreshToken，无法自动刷新，请重新登录 WorkBuddy"
                    )
                })?;
            if let Some(exp) = current.refresh_expires_at {
                if u128::from(exp) <= now_ms() {
                    bail!("账号「{label}」的 Refresh Token 已过期，请重新登录 WorkBuddy");
                }
            }
            let domain = self.refresh_domain(current.domain.as_deref());
            let url = self.refresh_url(&domain);
            let header_domain = domain
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_string();
            let snapshot = fs::read(&path)
                .with_context(|| format!("无法读取登录文件: {}", path.display()))?;

            let fresh = self.request_token_refresh(&url, &header_domain, &refresh_token)?;

            // If the file changed while our refresh request was in flight (for
            // example the desktop app refreshed it), prefer the newer file.
            let latest = fs::read(&path).unwrap_or_default();
            if latest != snapshot {
                let newer = self.load_slot(index, true)?;
                if newer.access_token != stale_access_token {
                    let _ = log_line(&format!(
                        "proxy: auth file for {label} changed during token refresh; using the newer file token"
                    ));
                    return Ok(newer);
                }
            }

            let mut raw_value: Value =
                serde_json::from_slice(&latest).context("登录文件不是有效 JSON")?;
            let mut decrypted = raw_value.clone();
            decrypt_value(&mut decrypted, &self.cache.key, &self.cache.key_id)
                .context("解密登录文件失败（无法写回刷新后的令牌）")?;
            let old_auth = decrypted.get("auth").cloned().unwrap_or_else(|| json!({}));
            let merged = merge_auth_after_refresh(&old_auth, &fresh)?;
            let access_plain = merged
                .get("accessToken")
                .and_then(Value::as_str)
                .context("刷新后的 accessToken 为空")?
                .to_string();
            let refresh_plain = merged
                .get("refreshToken")
                .and_then(Value::as_str)
                .context("刷新后的 refreshToken 为空")?
                .to_string();
            let mut auth_write = merged;
            auth_write["accessToken"] =
                encrypt_auth_field(&self.cache.key, &self.cache.key_id, &access_plain)?;
            auth_write["refreshToken"] =
                encrypt_auth_field(&self.cache.key, &self.cache.key_id, &refresh_plain)?;
            raw_value["auth"] = auth_write;
            let bytes = serde_json::to_vec(&raw_value)?;
            write_file_atomic(&path, &bytes, 5)
                .with_context(|| format!("写入刷新后的登录文件失败: {}", path.display()))?;

            let updated = self.load_slot(index, true)?;
            self.expired_warned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&label);
            let _ = log_line(&format!(
                "proxy: auto-refreshed access token for account {} (expiresAt={})",
                label,
                updated.expires_at.unwrap_or(0)
            ));
            Ok(updated)
        } else {
            let inline_idx = index - files;
            let current = {
                let list = self
                    .inline_current
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                list.get(inline_idx).cloned().context("内部错误：凭据槽位越界")?
            };
            if current.access_token != stale_access_token
                && current
                    .expires_at
                    .map(|exp| u128::from(exp) > now_ms())
                    .unwrap_or(true)
            {
                return self.load_slot(index, false);
            }
            let label = current.label.clone();
            let refresh_token = current
                .refresh_token
                .clone()
                .filter(|s| !s.trim().is_empty())
                .with_context(|| {
                    format!(
                        "账号「{label}」登录凭据中没有 refreshToken，无法自动刷新，请重新登录 WorkBuddy"
                    )
                })?;
            if let Some(exp) = current.refresh_expires_at {
                if u128::from(exp) <= now_ms() {
                    bail!("账号「{label}」的 Refresh Token 已过期，请重新登录 WorkBuddy");
                }
            }
            let domain = self.refresh_domain(current.domain.as_deref());
            let url = self.refresh_url(&domain);
            let header_domain = domain
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_string();
            let fresh = self.request_token_refresh(&url, &header_domain, &refresh_token)?;
            let old_auth = json!({
                "accessToken": current.access_token,
                "refreshToken": current.refresh_token,
                "expiresAt": current.expires_at,
                "refreshExpiresAt": current.refresh_expires_at,
                "domain": current.domain,
            });
            let merged = merge_auth_after_refresh(&old_auth, &fresh)?;
            {
                let mut list = self
                    .inline_current
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let entry = list
                    .get_mut(inline_idx)
                    .context("内部错误：凭据槽位越界")?;
                entry.access_token = merged
                    .get("accessToken")
                    .and_then(Value::as_str)
                    .context("刷新后的 accessToken 为空")?
                    .to_string();
                entry.refresh_token = merged
                    .get("refreshToken")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                entry.expires_at = merged.get("expiresAt").and_then(Value::as_u64);
                entry.refresh_expires_at =
                    merged.get("refreshExpiresAt").and_then(Value::as_u64);
                if entry.domain.is_none() {
                    entry.domain = merged
                        .get("domain")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
            }
            // Persist the refreshed token pair back into the account store so
            // it survives a proxy restart. Failure here does not invalidate
            // the in-memory refreshed token.
            if let (Some(account_id), Some(accounts_dir)) = (
                current.account_id.as_deref(),
                self.config.accounts_dir.as_deref(),
            ) {
                let persist = || -> Result<()> {
                    let raw = account_auth_bytes(
                        accounts_dir,
                        self.config.vault_key.as_ref(),
                        account_id,
                    )?;
                    let mut value: Value =
                        serde_json::from_slice(&raw).context("已保存账号数据不是有效 JSON")?;
                    let mut decrypted = value.clone();
                    decrypt_value(&mut decrypted, &self.cache.key, &self.cache.key_id)
                        .context("解密已保存账号失败")?;
                    let old_auth = decrypted
                        .get("auth")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let merged = merge_auth_after_refresh(&old_auth, &fresh)?;
                    let access_plain = merged
                        .get("accessToken")
                        .and_then(Value::as_str)
                        .context("刷新后的 accessToken 为空")?
                        .to_string();
                    let refresh_plain = merged
                        .get("refreshToken")
                        .and_then(Value::as_str)
                        .context("刷新后的 refreshToken 为空")?
                        .to_string();
                    let mut auth_write = merged;
                    auth_write["accessToken"] = encrypt_auth_field(
                        &self.cache.key,
                        &self.cache.key_id,
                        &access_plain,
                    )?;
                    auth_write["refreshToken"] = encrypt_auth_field(
                        &self.cache.key,
                        &self.cache.key_id,
                        &refresh_plain,
                    )?;
                    value["auth"] = auth_write;
                    let bytes = serde_json::to_vec(&value)?;
                    update_account_auth(
                        accounts_dir,
                        self.config.vault_key.as_ref(),
                        account_id,
                        &bytes,
                    )
                };
                if let Err(err) = persist() {
                    let _ = log_line(&format!(
                        "proxy: auto-refreshed token for {label} could not be saved to the account vault: {err:#}"
                    ));
                }
            }
            let updated = self.load_slot(index, false)?;
            self.expired_warned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&label);
            let _ = log_line(&format!(
                "proxy: auto-refreshed access token for account {} (expiresAt={})",
                label,
                updated.expires_at.unwrap_or(0)
            ));
            Ok(updated)
        }
    }

    /// Decrypt every configured credential once so key/target problems show
    /// up at startup instead of on the first proxied request.
    fn validate_targets(&self) -> Result<()> {
        for (idx, target) in self.config.targets.iter().enumerate() {
            let cred = self.load_slot(idx, true).with_context(|| {
                format!(
                    "账号「{}」登录凭据校验失败 ({})",
                    target.label,
                    target.auth_path.display()
                )
            })?;
            let _ = self.maybe_refresh(idx, cred);
        }
        for (offset, inline) in self.config.inline_credentials.iter().enumerate() {
            let idx = self.config.targets.len() + offset;
            let cred = self.load_slot(idx, true)
                .with_context(|| format!("账号「{}」登录凭据校验失败", inline.label))?;
            let _ = self.maybe_refresh(idx, cred);
        }
        Ok(())
    }

    fn choose_index(&self) -> usize {
        let count = self.slot_count();
        if count <= 1 {
            return 0;
        }
        if self.config.rotate {
            self.cursor.fetch_add(1, Ordering::Relaxed) % count
        } else {
            0
        }
    }

    fn next_index(&self, from: usize) -> usize {
        let count = self.slot_count();
        if count == 0 {
            0
        } else {
            (from + 1) % count
        }
    }

    fn max_attempts(&self) -> usize {
        if self.config.rotate && self.slot_count() > 1 {
            self.slot_count().min(3)
        } else {
            2
        }
    }
}

/// A running proxy server. Dropping it stops the listener.
pub struct RunningProxy {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    server: Arc<Server>,
    state: Arc<ProxyState>,
    join: Option<JoinHandle<()>>,
}

impl RunningProxy {
    /// Validate credentials, bind the local port and start serving in a
    /// background thread.
    pub fn start(config: ProxyConfig) -> Result<Self> {
        let mut state = Arc::new(ProxyState::new(config)?);
        state.validate_targets()?;
        let listen = state.config.listen.clone();
        let server = Server::http(listen.as_str())
            .map_err(|e| anyhow::anyhow!("无法监听 {listen}: {e}"))?;
        let addr = server
            .server_addr()
            .to_ip()
            .context("监听地址不是有效的 IP 地址")?;
        // Reflect the actually bound address (matters when listening on port 0).
        if let Some(inner) = Arc::get_mut(&mut state) {
            inner.config.listen = addr.to_string();
        }
        let server = Arc::new(server);
        let shutdown = Arc::new(AtomicBool::new(false));

        let worker_server = Arc::clone(&server);
        let worker_state = Arc::clone(&state);
        let worker_shutdown = Arc::clone(&shutdown);
        let join = thread::Builder::new()
            .name("workbuddy-proxy".to_string())
            .spawn(move || accept_loop(worker_server, worker_state, worker_shutdown))
            .context("启动反代服务线程失败")?;

        Ok(Self {
            addr,
            shutdown,
            server,
            state,
            join: Some(join),
        })
    }

    /// Actual bound address (useful with port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Base URL clients should use.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// OpenAI-compatible base URL (ends with `/v1`).
    pub fn endpoint(&self) -> String {
        format!("{}/v1", self.base_url())
    }

    /// Whether the server loop is still running.
    pub fn is_running(&self) -> bool {
        !self.shutdown.load(Ordering::SeqCst)
    }

    /// Ask the server loop to stop.
    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.server.unblock();
    }

    /// Block the current thread until the proxy is stopped.
    pub fn wait(mut self) {
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    /// Human-readable startup banner lines (no secrets).
    pub fn banner(&self) -> Vec<String> {
        let cfg = &self.state.config;
        let mut lines = Vec::new();
        lines.push(format!(
            "[OK] 本地反代已启动: {}",
            self.base_url()
        ));
        lines.push(format!("     上游地址: {}", cfg.upstream));
        lines.push(format!(
            "     配置档: {} / 区域: {}",
            cfg.profile.as_str(),
            cfg.region.as_str()
        ));
        let slots = cfg.targets.len() + cfg.inline_credentials.len();
        let mode = if cfg.rotate && slots > 1 {
            format!("轮询 {} 个账号", slots)
        } else {
            format!("使用账号「{}」", self.state.slot_label(0))
        };
        lines.push(format!("     凭据: {mode}"));
        lines.push(format!("     OpenAI Base URL : {}", self.endpoint()));
        lines.push(format!("     Anthropic Base  : {} (POST /messages)", self.base_url()));
        lines.push(format!("     默认模型        : {}", cfg.default_model));
        lines.push(format!(
            "     本地访问密钥: {}",
            if cfg.api_key.is_some() { "已启用" } else { "未启用（仅建议监听 127.0.0.1）" }
        ));
        lines.push(format!(
            "     状态接口: {}{}/status",
            self.base_url(),
            PROXY_CONTROL_PREFIX
        ));
        lines.push("     按 Ctrl+C 停止反代。".to_string());
        lines
    }
}

impl Drop for RunningProxy {
    fn drop(&mut self) {
        self.stop();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn accept_loop(server: Arc<Server>, state: Arc<ProxyState>, shutdown: Arc<AtomicBool>) {
    while !shutdown.load(Ordering::SeqCst) {
        match server.recv_timeout(Duration::from_millis(250)) {
            Ok(Some(request)) => {
                let state = Arc::clone(&state);
                let spawned = thread::Builder::new()
                    .name("wb-proxy-request".to_string())
                    .spawn(move || {
                        if let Err(err) = handle_request(&state, request) {
                            let _ = log_line(&format!("proxy: request handler error: {err:#}"));
                        }
                    });
                if let Err(err) = spawned {
                    let _ = log_line(&format!("proxy: failed to spawn request thread: {err}"));
                }
            }
            Ok(None) => {}
            Err(_) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

// ============================================================
// Request handling
// ============================================================

struct ClientRequestInfo {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    remote: Option<String>,
}

impl ClientRequestInfo {
    fn from_request(request: &Request) -> Self {
        let mut headers = Vec::with_capacity(request.headers().len());
        for header in request.headers() {
            headers.push((
                header.field.as_str().as_str().to_string(),
                header.value.as_str().to_string(),
            ));
        }
        Self {
            method: request.method().as_str().to_ascii_uppercase(),
            path: normalize_request_path(request.url()),
            headers,
            remote: request.remote_addr().map(|a| a.ip().to_string()),
        }
    }
}

fn normalize_request_path(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return "/".to_string();
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        if let Some(scheme_end) = url.find("://") {
            let after_scheme = &url[scheme_end + 3..];
            return match after_scheme.find('/') {
                Some(idx) => after_scheme[idx..].to_string(),
                None => "/".to_string(),
            };
        }
    }
    if url.starts_with('/') {
        url.to_string()
    } else {
        format!("/{url}")
    }
}

fn handle_request(state: &Arc<ProxyState>, mut request: Request) -> Result<()> {
    let started = Instant::now();
    let info = ClientRequestInfo::from_request(&request);
    let cors = state.config.cors;
    state.counters.total.fetch_add(1, Ordering::Relaxed);

    let path_only = info.path.split('?').next().unwrap_or("/");

    // ---- local control endpoints ----
    if path_only == format!("{PROXY_CONTROL_PREFIX}/health") {
        let body = json!({
            "status": "ok",
            "service": "workbuddy-proxy",
            "version": env!("CARGO_PKG_VERSION"),
            "protocols": ["openai", "anthropic"],
        });
        return respond_json(request, 200, &body, cors);
    }
    if path_only == format!("{PROXY_CONTROL_PREFIX}/status") {
        if let Some(expected) = &state.config.api_key {
            if !client_authorized(&info.headers, expected, &state.config) {
                state.counters.unauthorized.fetch_add(1, Ordering::Relaxed);
                return respond_proxy_error(
                    request,
                    401,
                    "unauthorized",
                    "本地反代访问密钥缺失或错误",
                    cors,
                );
            }
        }
        let (status, body) = build_status(state);
        return respond_json(request, status, &body, cors);
    }

    // ---- CORS preflight ----
    if info.method == "OPTIONS" {
        let mut response = Response::empty(StatusCode(204));
        if cors {
            for header in cors_headers() {
                response.add_header(header);
            }
        }
        request.respond(response)?;
        return Ok(());
    }

    // ---- local access key ----
    if let Some(expected) = &state.config.api_key {
        if !client_authorized(&info.headers, expected, &state.config) {
            state.counters.unauthorized.fetch_add(1, Ordering::Relaxed);
            if state.config.verbose {
                log_request(
                    state,
                    &info,
                    "401 local api-key check failed",
                    0,
                    started.elapsed(),
                );
            }
            if path_only == "/v1/messages" || path_only == "/messages" {
                let err = anthropic_error(
                    "本地反代访问密钥缺失或错误（请使用启动时设置的 --api-key）",
                    "authentication_error",
                );
                return respond_json(request, 401, &err, cors);
            }
            return respond_proxy_error(
                request,
                401,
                "unauthorized",
                "本地反代访问密钥缺失或错误（请使用启动时设置的 --api-key）",
                cors,
            );
        }
    }

    if info.method == "CONNECT" {
        return respond_proxy_error(
            request,
            405,
            "method_not_allowed",
            "反代仅支持 HTTP 请求转发，不支持 CONNECT 隧道",
            cors,
        );
    }

    // ---- read request body ----
    let body = match read_request_body(&mut request, state.config.max_body_bytes) {
        Ok(body) => body,
        Err(BodyError::TooLarge(size)) => {
            state.counters.errors.fetch_add(1, Ordering::Relaxed);
            return respond_proxy_error(
                request,
                413,
                "payload_too_large",
                &format!(
                    "请求体过大 ({size} 字节)，上限为 {} 字节",
                    state.config.max_body_bytes
                ),
                cors,
            );
        }
        Err(BodyError::Io(err)) => {
            state.counters.errors.fetch_add(1, Ordering::Relaxed);
            return respond_proxy_error(
                request,
                400,
                "invalid_body",
                &format!("读取请求体失败: {err}"),
                cors,
            );
        }
    };

    // ---- protocol-translation endpoints (OpenAI / Anthropic) ----
    match (info.method.as_str(), path_only) {
        ("GET", "/") | ("GET", "/health") | ("GET", "/v1") => {
            let endpoint = state.config.endpoint();
            let body = json!({
                "status": "ok",
                "service": "workbuddy-proxy",
                "protocols": ["openai", "anthropic"],
                "endpoint": endpoint,
                "openaiBaseUrl": endpoint,
                "anthropicBaseUrl": state.config.base_url(),
                "endpoints": {
                    "openai": format!("{endpoint}/chat/completions"),
                    "anthropic": format!("{endpoint}/messages"),
                    "models": format!("{endpoint}/models"),
                },
                "defaultModel": state.config.default_model,
                "models": state.config.models.len(),
                "profile": state.config.profile.as_str(),
                "region": state.config.region.as_str(),
            });
            return respond_json(request, 200, &body, cors);
        }
        ("GET", "/v1/models") | ("GET", "/models") => {
            let data: Vec<Value> = state
                .config
                .models
                .iter()
                .map(|m| {
                    json!({
                        "id": m.id,
                        "object": "model",
                        "created": 0,
                        "owned_by": "workbuddy",
                        "name": m.name,
                        "vendor": m.vendor,
                    })
                })
                .collect();
            return respond_json(request, 200, &json!({"object": "list", "data": data}), cors);
        }
        ("GET", p) if p.starts_with("/v1/models/") || p.starts_with("/models/") => {
            let id = p.rsplit('/').next().unwrap_or("");
            let body = match state.config.models.iter().find(|m| m.id == id) {
                Some(m) => json!({
                    "id": m.id,
                    "object": "model",
                    "created": 0,
                    "owned_by": "workbuddy",
                    "name": m.name,
                }),
                None => openai_error(
                    &format!("The model '{id}' does not exist"),
                    "invalid_request_error",
                    Some("model_not_found"),
                ),
            };
            let status = if body.get("error").is_some() { 404 } else { 200 };
            return respond_json(request, status, &body, cors);
        }
        ("POST", "/v1/chat/completions") | ("POST", "/chat/completions") => {
            return proxy_chat(request, state, &body, cors, started, &info);
        }
        ("POST", "/v1/messages") | ("POST", "/messages") => {
            return proxy_messages(request, state, &body, cors, started, &info);
        }
        _ => {}
    }

    // ---- pass-through forward with token injection ----
    let upstream_url = build_upstream_url(&state.config.upstream, &info.path);
    let max_attempts = state.max_attempts();
    let mut index = state.choose_index();
    let mut attempt = 0usize;

    loop {
        let label = state.slot_label(index).to_string();
        let cred = match state.load_slot_fresh(index) {
            Ok(cred) => cred,
            Err(err) => {
                state.counters.errors.fetch_add(1, Ordering::Relaxed);
                let msg = format!("{err:#}");
                let _ = log_line(&format!(
                    "proxy: credential load failed for {}: {msg}",
                    label
                ));
                return respond_proxy_error(
                    request,
                    502,
                    "credential_unavailable",
                    &format!("无法加载账号「{label}」的登录凭据: {msg}"),
                    cors,
                );
            }
        };
        warn_if_expired(state, &label, &cred);

        let headers = build_upstream_headers(state, &info, &cred, path_only);
        let response = send_upstream(state, &info.method, &upstream_url, &headers, &body);

        match response {
            Err(err) => {
                state.counters.errors.fetch_add(1, Ordering::Relaxed);
                let msg = format!("{err:#}");
                let _ = log_line(&format!(
                    "proxy: upstream request failed {} {} -> {msg}",
                    info.method, upstream_url
                ));
                if state.config.verbose {
                    log_request(
                        state,
                        &info,
                        &format!("502 upstream error: {msg}"),
                        0,
                        started.elapsed(),
                    );
                }
                return respond_proxy_error(
                    request,
                    502,
                    "upstream_unreachable",
                    &format!("请求上游失败 ({upstream_url}): {msg}"),
                    cors,
                );
            }
            Ok(resp) => {
                if resp.status() == 401 && attempt + 1 < max_attempts {
                    if let Some(next) = state.prepare_retry_after_401(index, &cred) {
                        state.counters.retries.fetch_add(1, Ordering::Relaxed);
                        attempt += 1;
                        let _ = log_line(&format!(
                            "proxy: upstream 401 for {}, retrying with {} (attempt {}/{})",
                            upstream_url,
                            state.slot_label(next),
                            attempt + 1,
                            max_attempts
                        ));
                        index = next;
                        continue;
                    }
                }
                let status = resp.status();
                let notice = if status == 401 {
                    if let Some(reason) = state.recent_refresh_failure(index) {
                        let _ = log_line(&format!(
                            "proxy: account {label} still rejected with 401 after refresh failure ({reason}); sign in to WorkBuddy again"
                        ));
                    }
                    Some("token-rejected; refresh-failed-or-unavailable; sign-in-to-WorkBuddy")
                } else {
                    None
                };
                if status >= 400 {
                    state.counters.errors.fetch_add(1, Ordering::Relaxed);
                } else {
                    state.counters.forwarded.fetch_add(1, Ordering::Relaxed);
                }
                if state.config.verbose {
                    log_request(
                        state,
                        &info,
                        &format!(
                            "{} account={} attempt={} upstream={}",
                            status,
                            label,
                            attempt + 1,
                            upstream_url
                        ),
                        body.len(),
                        started.elapsed(),
                    );
                }
                return relay_response(request, resp, &info.method, cors, notice.as_deref());
            }
        }
    }
}

fn openai_error(message: &str, kind: &str, code: Option<&str>) -> Value {
    json!({"error": {"message": message, "type": kind, "code": code}})
}

fn chat_completions_url(cfg: &ProxyConfig) -> String {
    let base = cfg.upstream.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        build_upstream_url(base, "/v2/chat/completions")
    }
}

fn translated_upstream_info() -> ClientRequestInfo {
    ClientRequestInfo {
        method: "POST".to_string(),
        path: "/v1/chat/completions".to_string(),
        headers: vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Accept".to_string(), "text/event-stream".to_string()),
        ],
        remote: None,
    }
}

/// Send a translated request upstream, rotating or reloading credentials and
/// retrying once on 401 (same behaviour as the pass-through route).
fn send_translated(
    state: &Arc<ProxyState>,
    payload: &[u8],
    verbose_info: &ClientRequestInfo,
    started: Instant,
) -> std::result::Result<ureq::Response, (u16, String)> {
    let url = chat_completions_url(&state.config);
    let upstream_info = translated_upstream_info();
    let max_attempts = state.max_attempts();
    let mut index = state.choose_index();
    let mut attempt = 0usize;
    loop {
        let label = state.slot_label(index).to_string();
        let cred = match state.load_slot_fresh(index) {
            Ok(cred) => cred,
            Err(err) => {
                state.counters.errors.fetch_add(1, Ordering::Relaxed);
                let msg = format!("{err:#}");
                let _ = log_line(&format!(
                    "proxy: credential load failed for {}: {msg}",
                    label
                ));
                return Err((502, format!("无法加载账号「{label}」的登录凭据: {msg}")));
            }
        };
        warn_if_expired(state, &label, &cred);
        let headers = build_upstream_headers(state, &upstream_info, &cred, "/v2/chat/completions");
        match send_upstream(state, "POST", &url, &headers, payload) {
            Err(err) => {
                state.counters.errors.fetch_add(1, Ordering::Relaxed);
                let msg = format!("{err:#}");
                let _ = log_line(&format!(
                    "proxy: upstream request failed POST {url} -> {msg}"
                ));
                if state.config.verbose {
                    log_request(
                        state,
                        verbose_info,
                        &format!("502 upstream error: {msg}"),
                        payload.len(),
                        started.elapsed(),
                    );
                }
                return Err((502, format!("请求上游失败 ({url}): {msg}")));
            }
            Ok(resp) => {
                if resp.status() == 401 && attempt + 1 < max_attempts {
                    if let Some(next) = state.prepare_retry_after_401(index, &cred) {
                        state.counters.retries.fetch_add(1, Ordering::Relaxed);
                        attempt += 1;
                        let _ = log_line(&format!(
                            "proxy: upstream 401 for {}, retrying with {} (attempt {}/{})",
                            url,
                            state.slot_label(next),
                            attempt + 1,
                            max_attempts
                        ));
                        index = next;
                        continue;
                    }
                }
                let status = resp.status();
                if status >= 400 {
                    state.counters.errors.fetch_add(1, Ordering::Relaxed);
                } else {
                    state.counters.forwarded.fetch_add(1, Ordering::Relaxed);
                }
                if state.config.verbose {
                    log_request(
                        state,
                        verbose_info,
                        &format!(
                            "{} account={} attempt={} upstream={}",
                            status,
                            label,
                            attempt + 1,
                            url
                        ),
                        payload.len(),
                        started.elapsed(),
                    );
                }
                return Ok(resp);
            }
        }
    }
}

fn proxy_chat(
    request: Request,
    state: &Arc<ProxyState>,
    raw_body: &[u8],
    cors: bool,
    started: Instant,
    client_info: &ClientRequestInfo,
) -> Result<()> {
    let cfg = &state.config;
    let mut body: Value = match serde_json::from_slice(raw_body) {
        Ok(v) => v,
        Err(err) => {
            respond_json(
                request,
                400,
                &openai_error(
                    &format!("请求体不是有效 JSON: {err}"),
                    "invalid_request_error",
                    None,
                ),
                cors,
            )?;
            return Ok(());
        }
    };
    let Some(obj) = body.as_object_mut() else {
        respond_json(
            request,
            400,
            &openai_error("请求体必须是 JSON 对象", "invalid_request_error", None),
            cors,
        )?;
        return Ok(());
    };
    let requested_model = obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let known = cfg.models.iter().any(|m| m.id == requested_model);
    if !known {
        obj.insert("model".to_string(), Value::String(cfg.default_model.clone()));
    }
    let client_wants_stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
    obj.insert("stream".to_string(), Value::Bool(true));
    let payload = match serde_json::to_vec(&body) {
        Ok(b) => b,
        Err(err) => {
            respond_json(
                request,
                400,
                &openai_error(
                    &format!("序列化请求失败: {err}"),
                    "invalid_request_error",
                    None,
                ),
                cors,
            )?;
            return Ok(());
        }
    };

    let resp = match send_translated(state, &payload, client_info, started) {
        Ok(r) => r,
        Err((status, message)) => {
            respond_json(
                request,
                status,
                &openai_error(&message, "upstream_error", Some("upstream_error")),
                cors,
            )?;
            return Ok(());
        }
    };

    if resp.status() >= 400 {
        let status = resp.status();
        let text = resp.into_string().unwrap_or_default();
        let mut value = match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.get("error").is_some() => v,
            _ => openai_error(
                &upstream_error_message(status, &text),
                "upstream_error",
                Some("upstream_error"),
            ),
        };
        if status == 401 {
            if let Some(message) = value
                .pointer_mut("/error/message")
                .and_then(|v| v.as_str())
                .map(str::to_string)
            {
                let mut hint = message;
                hint.push_str("（自动刷新登录令牌失败或不可用，请重新登录 WorkBuddy 后重试）");
                value["error"]["message"] = Value::String(hint);
            }
        }
        respond_json(request, status, &value, cors)?;
        return Ok(());
    }

    let content_type = resp.header("content-type").unwrap_or("").to_string();
    if !content_type.contains("text/event-stream") {
        let status = resp.status();
        let text = resp.into_string().unwrap_or_default();
        let (status, value) = match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.get("error").is_some() => (if status >= 400 { status } else { 502 }, v),
            Ok(v) if v.get("choices").is_some() => (200, v),
            _ => (
                502,
                openai_error(
                    &upstream_error_message(502, &text),
                    "upstream_error",
                    Some("upstream_error"),
                ),
            ),
        };
        respond_json(request, status, &value, cors)?;
        return Ok(());
    }

    let upstream = resp.into_reader();
    if client_wants_stream {
        relay_stream(request, upstream, cors, &requested_model);
    } else {
        aggregate_stream(request, upstream, &requested_model, cors)?;
    }
    Ok(())
}

fn proxy_messages(
    request: Request,
    state: &Arc<ProxyState>,
    raw_body: &[u8],
    cors: bool,
    started: Instant,
    client_info: &ClientRequestInfo,
) -> Result<()> {
    let cfg = &state.config;
    let body: Value = match serde_json::from_slice(raw_body) {
        Ok(v) => v,
        Err(err) => {
            respond_json(
                request,
                400,
                &anthropic_error(
                    &format!("Invalid JSON body: {err}"),
                    "invalid_request_error",
                ),
                cors,
            )?;
            return Ok(());
        }
    };
    let (openai_body, requested_model, wants_stream) = match anthropic_to_openai(&body, cfg) {
        Ok(v) => v,
        Err(err) => {
            respond_json(
                request,
                400,
                &anthropic_error(&err, "invalid_request_error"),
                cors,
            )?;
            return Ok(());
        }
    };
    let payload = match serde_json::to_vec(&openai_body) {
        Ok(b) => b,
        Err(err) => {
            respond_json(
                request,
                400,
                &anthropic_error(
                    &format!("Failed to serialize request: {err}"),
                    "invalid_request_error",
                ),
                cors,
            )?;
            return Ok(());
        }
    };
    let resp = match send_translated(state, &payload, client_info, started) {
        Ok(r) => r,
        Err((status, message)) => {
            respond_json(
                request,
                status,
                &anthropic_error(&message, anthropic_error_type(status)),
                cors,
            )?;
            return Ok(());
        }
    };
    if resp.status() >= 400 {
        let status = resp.status();
        let text = resp.into_string().unwrap_or_default();
        let mut message = upstream_error_message(status, &text);
        if status == 401 {
            message.push_str("（自动刷新登录令牌失败或不可用，请重新登录 WorkBuddy 后重试）");
        }
        respond_json(
            request,
            status,
            &anthropic_error(&message, anthropic_error_type(status)),
            cors,
        )?;
        return Ok(());
    }
    let content_type = resp.header("content-type").unwrap_or("").to_string();
    if !content_type.contains("text/event-stream") {
        let status = resp.status();
        let text = resp.into_string().unwrap_or_default();
        let (status, message) = if status >= 400 {
            (status, upstream_error_message(status, &text))
        } else {
            (502, upstream_error_message(502, &text))
        };
        respond_json(
            request,
            status,
            &anthropic_error(&message, anthropic_error_type(status)),
            cors,
        )?;
        return Ok(());
    }
    let upstream = resp.into_reader();
    if wants_stream {
        relay_anthropic_stream(request, upstream, &requested_model, cors);
    } else {
        match collect_upstream(BufReader::new(upstream)) {
            Ok(agg) => {
                respond_json(request, 200, &to_anthropic_response(&agg, &requested_model), cors)?
            }
            Err(err) => respond_json(
                request,
                502,
                &anthropic_error(&format!("Upstream error: {err}"), "api_error"),
                cors,
            )?,
        }
    }
    Ok(())
}

fn warn_if_expired(state: &ProxyState, label: &str, cred: &CachedCredential) {
    if !credential_expired(cred) {
        return;
    }
    let mut warned = state.expired_warned.lock().unwrap_or_else(|e| e.into_inner());
    if warned.insert(label.to_string()) {
        let can_refresh = cred.refresh_token.is_some();
        let _ = log_line(&format!(
            "proxy: access token for account {} is expired; {}",
            label,
            if can_refresh {
                "automatic refresh was not possible, will retry after 401"
            } else {
                "no refreshToken available, please sign in to WorkBuddy again"
            }
        ));
    }
}

fn log_request(
    state: &ProxyState,
    info: &ClientRequestInfo,
    outcome: &str,
    body_len: usize,
    elapsed: Duration,
) {
    let remote = info.remote.as_deref().unwrap_or("-");
    let line = format!(
        "[proxy] {} {} from {} ({} bytes, {} ms) -> {}",
        info.method,
        info.path,
        remote,
        body_len,
        elapsed.as_millis(),
        outcome
    );
    println!("{line}");
    let _ = log_line(&line);
    let _ = state;
}

enum BodyError {
    TooLarge(usize),
    Io(std::io::Error),
}

fn read_request_body(request: &mut Request, max: usize) -> std::result::Result<Vec<u8>, BodyError> {
    if let Some(len) = request.body_length() {
        if len > max {
            return Err(BodyError::TooLarge(len));
        }
    }
    let mut body = Vec::new();
    {
        let reader = request.as_reader();
        let mut limited = reader.take((max as u64).saturating_add(1));
        limited.read_to_end(&mut body).map_err(BodyError::Io)?;
    }
    if body.len() > max {
        return Err(BodyError::TooLarge(body.len()));
    }
    Ok(body)
}

fn send_upstream(
    state: &ProxyState,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<ureq::Response, ureq::Error> {
    let mut req = state.agent.request(method, url);
    for (name, value) in headers {
        req = req.set(name, value);
    }
    // ureq 2 reports HTTP 4xx/5xx as Err(Error::Status), but those are normal
    // upstream responses we must relay (and 401 is inspected for a retry).
    let result = if body.is_empty() {
        req.call()
    } else {
        req.send_bytes(body)
    };
    match result {
        Ok(resp) => Ok(resp),
        Err(ureq::Error::Status(_, resp)) => Ok(resp),
        Err(err) => Err(err),
    }
}

/// Relay a forwarded upstream response back to the local client, preserving
/// status, headers and streaming body.
fn relay_response(
    request: Request,
    resp: ureq::Response,
    method: &str,
    cors: bool,
    notice: Option<&str>,
) -> Result<()> {
    let status = resp.status();
    let content_length = resp
        .header("Content-Length")
        .and_then(|v| v.trim().parse::<usize>().ok());
    let mut headers = Vec::new();
    for name in resp.headers_names() {
        let lower = name.to_ascii_lowercase();
        if is_hop_by_hop(&lower) || lower == "content-length" {
            continue;
        }
        if cors && lower.starts_with("access-control-") {
            continue;
        }
        for value in resp.all(&name) {
            if let Ok(header) = Header::from_bytes(name.as_bytes(), value.as_bytes()) {
                headers.push(header);
            }
        }
    }
    if let Some(notice) = notice {
        let ascii: String = notice
            .chars()
            .map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '?' })
            .take(500)
            .collect();
        if let Ok(header) = Header::from_bytes(
            b"X-WorkBuddy-Proxy-Notice".as_slice(),
            ascii.as_bytes(),
        ) {
            headers.push(header);
        }
    }
    if cors {
        headers.extend(cors_headers());
    }

    let no_body = method.eq_ignore_ascii_case("HEAD") || status == 204 || status == 304;
    let data_length = if no_body { None } else { content_length };
    let reader = resp.into_reader();
    let response = Response::new(StatusCode(status), headers, reader, data_length, None);
    request.respond(response)?;
    Ok(())
}

fn respond_json(request: Request, status: u16, body: &Value, cors: bool) -> Result<()> {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let mut response = Response::from_string(text)
        .with_status_code(StatusCode(status))
        .with_header(header_or_panic("Content-Type", "application/json; charset=utf-8"));
    if cors {
        for header in cors_headers() {
            response.add_header(header);
        }
    }
    request.respond(response)?;
    Ok(())
}

fn respond_proxy_error(
    request: Request,
    status: u16,
    code: &str,
    message: &str,
    cors: bool,
) -> Result<()> {
    let body = json!({
        "error": {
            "message": message,
            "type": "workbuddy_proxy_error",
            "code": code,
        }
    });
    respond_json(request, status, &body, cors)
}

fn header_or_panic(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes())
        .expect("static proxy response header must be valid ASCII")
}

fn cors_headers() -> Vec<Header> {
    vec![
        header_or_panic("Access-Control-Allow-Origin", "*"),
        header_or_panic(
            "Access-Control-Allow-Methods",
            "GET, POST, PUT, PATCH, DELETE, OPTIONS, HEAD",
        ),
        header_or_panic(
            "Access-Control-Allow-Headers",
            "Authorization, Content-Type, Accept, Origin, X-API-Key, X-Requested-With, X-Conversation-ID, X-Conversation-Request-ID, X-Trace-ID, X-Request-ID, X-Stainless-Arch, X-Stainless-Lang, X-Stainless-Os, X-Stainless-Package-Version, X-Stainless-Runtime, X-Stainless-Runtime-Version",
        ),
        header_or_panic("Access-Control-Max-Age", "86400"),
    ]
}

fn build_status(state: &ProxyState) -> (u16, Value) {
    let mut accounts = Vec::new();
    for idx in 0..state.slot_count() {
        let label = state.slot_label(idx);
        match state.load_slot(idx, false) {
            Ok(cred) => accounts.push(json!({
                "label": label,
                "uid": cred.uid,
                "keyId": cred.key_id,
                "expiresAt": cred.expires_at,
                "accessExpired": credential_expired(&cred),
                "refreshable": cred.refresh_token.is_some(),
                "refreshExpiresAt": cred.refresh_expires_at,
                "refreshExpired": cred
                    .refresh_expires_at
                    .map(|exp| u128::from(exp) <= now_ms())
                    .unwrap_or(false),
                "loadedAt": cred.loaded_at_ms,
            })),
            Err(err) => accounts.push(json!({
                "label": label,
                "loaded": false,
                "error": format!("{err:#}"),
            })),
        }
    }
    let now = now_ms();
    let body = json!({
        "status": "ok",
        "service": "workbuddy-proxy",
        "version": env!("CARGO_PKG_VERSION"),
        "listen": state.config.listen,
        "upstream": state.config.upstream,
        "profile": state.config.profile.as_str(),
        "region": state.config.region.as_str(),
        "rotate": state.config.rotate,
        "apiKeyRequired": state.config.api_key.is_some(),
        "defaultModel": state.config.default_model,
        "protocols": ["openai", "anthropic"],
        "accounts": accounts,
        "requests": {
            "total": state.counters.total.load(Ordering::Relaxed),
            "forwarded": state.counters.forwarded.load(Ordering::Relaxed),
            "errors": state.counters.errors.load(Ordering::Relaxed),
            "unauthorized": state.counters.unauthorized.load(Ordering::Relaxed),
            "retries": state.counters.retries.load(Ordering::Relaxed),
        },
        "uptimeMs": now.saturating_sub(state.started_at_ms),
    });
    (200, body)
}

// ============================================================
// Header helpers
// ============================================================

fn client_authorized(headers: &[(String, String)], expected: &str, cfg: &ProxyConfig) -> bool {
    let expected = expected.as_bytes();
    // Primary configured header, e.g. Authorization: Bearer <api-key>.
    if let Some(value) = header_value(headers, &cfg.api_key_header) {
        if let Some(token) = value.strip_prefix(cfg.api_key_prefix.as_str()) {
            if constant_time_eq(token.as_bytes(), expected) {
                return true;
            }
        } else if cfg.api_key_prefix.is_empty() && constant_time_eq(value.as_bytes(), expected) {
            return true;
        }
        // Also accept the raw key without prefix in the configured header.
        if constant_time_eq(value.as_bytes(), expected) {
            return true;
        }
    }
    // Common fallbacks so OpenAI/Anthropic-style SDKs work out of the box:
    // `x-api-key: <key>` and `api-key: <key>`.
    for name in ["x-api-key", "api-key"] {
        if let Some(value) = header_value(headers, name) {
            if constant_time_eq(value.as_bytes(), expected) {
                return true;
            }
            if let Some(token) = value.strip_prefix("Bearer ") {
                if constant_time_eq(token.as_bytes(), expected) {
                    return true;
                }
            }
        }
    }
    false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
}

fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    headers.push((name.to_string(), value.to_string()));
}

fn set_header_if_absent(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    if !has_header(headers, name) {
        headers.push((name.to_string(), value.to_string()));
    }
}

fn is_hop_by_hop(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn connection_header_tokens(headers: &[(String, String)]) -> Vec<String> {
    let mut tokens = Vec::new();
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("connection") {
            for token in value.split(',') {
                let token = token.trim().to_ascii_lowercase();
                if !token.is_empty() {
                    tokens.push(token);
                }
            }
        }
    }
    tokens
}

fn build_upstream_headers(
    state: &ProxyState,
    info: &ClientRequestInfo,
    cred: &CachedCredential,
    path_only: &str,
) -> Vec<(String, String)> {
    let cfg = &state.config;
    let conn_tokens = connection_header_tokens(&info.headers);
    let mut out: Vec<(String, String)> = Vec::with_capacity(info.headers.len() + 20);

    for (name, value) in &info.headers {
        let lower = name.to_ascii_lowercase();
        if is_hop_by_hop(&lower) || conn_tokens.iter().any(|t| t == &lower) {
            continue;
        }
        if matches!(
            lower.as_str(),
            "host" | "content-length" | "authorization" | "x-api-key" | "api-key"
        ) {
            continue;
        }
        if lower == cfg.auth_header.to_ascii_lowercase() {
            continue;
        }
        // Never forward the local access key, even if the client put it in a
        // custom configured header instead of Authorization / x-api-key.
        if cfg.api_key.is_some() && lower == cfg.api_key_header.to_ascii_lowercase() {
            continue;
        }
        // Never let a client spoof the identity headers the proxy manages.
        if matches!(
            lower.as_str(),
            "x-user-id" | "x-remote-user" | "x-forwarded-for" | "x-forwarded-host" | "x-forwarded-proto"
        ) {
            continue;
        }
        if cfg.profile == ProxyProfile::WorkBuddy
            && matches!(
                lower.as_str(),
                "origin" | "referer" | "user-agent" | "accept-language"
            )
        {
            continue;
        }
        out.push((name.clone(), value.clone()));
    }

    // Upstream auth header with the decrypted access token.
    set_header(
        &mut out,
        &cfg.auth_header,
        &format!("{}{}", cfg.auth_prefix, cred.access_token),
    );

    match cfg.profile {
        ProxyProfile::WorkBuddy => apply_workbuddy_headers(&mut out, cfg, cred, path_only),
        ProxyProfile::Generic => {
            if let Some(uid) = cred.uid.as_deref().filter(|s| !s.is_empty()) {
                set_header_if_absent(&mut out, "X-User-Id", uid);
            }
        }
    }

    // Forwarding metadata (not client-controlled).
    if let Some(remote) = &info.remote {
        set_header(&mut out, "X-Forwarded-For", remote);
    }
    set_header(&mut out, "X-Forwarded-Proto", "http");

    // User supplied extra headers take highest priority.
    for (name, value) in &cfg.extra_headers {
        set_header(&mut out, name, value);
    }
    out
}

fn apply_workbuddy_headers(
    headers: &mut Vec<(String, String)>,
    cfg: &ProxyConfig,
    cred: &CachedCredential,
    path_only: &str,
) {
    let global = cfg.region == ProxyRegion::Global;
    let origin = if global {
        "https://www.workbuddy.ai"
    } else {
        "https://www.codebuddy.cn"
    };
    let user_agent = if global {
        format!(
            "WorkBuddy/{ver} WorkBuddy AI/{ver} CLI/{cli}",
            ver = WORKBUDDY_CLIENT_VERSION,
            cli = WORKBUDDY_CLI_VERSION
        )
    } else {
        format!(
            "WorkBuddy/{ver} WorkBuddy/{ver} CLI/{cli}",
            ver = WORKBUDDY_CLIENT_VERSION,
            cli = WORKBUDDY_CLI_VERSION
        )
    };
    set_header(headers, "User-Agent", &user_agent);
    set_header(headers, "Origin", origin);
    set_header(headers, "Referer", &format!("{origin}/"));
    set_header(headers, "Accept-Language", if global { "en-US" } else { "zh-CN" });
    set_header(headers, "X-Requested-With", "XMLHttpRequest");
    set_header_if_absent(headers, "X-CodeBuddy-Request", "1");
    set_header(headers, "X-No-Authorization", "1");

    match cred.uid.as_deref().filter(|s| !s.is_empty()) {
        Some(uid) => {
            set_header(headers, "X-User-Id", uid);
            set_header_if_absent(headers, "X-Machine-ID", &derive_stable_id(uid, "machine"));
            set_header_if_absent(headers, "X-Session-ID", &derive_stable_id(uid, "session"));
        }
        None => set_header(headers, "X-No-User-Id", "1"),
    }

    if global {
        set_header(headers, "X-No-Enterprise-Id", "1");
        set_header(headers, "X-Domain", "www.workbuddy.ai");
        set_header(headers, "X-No-Department-Info", "1");
    } else {
        match cred.enterprise_id.as_deref().filter(|s| !s.is_empty()) {
            Some(enterprise) => set_header(headers, "X-Enterprise-Id", enterprise),
            None => set_header(headers, "X-No-Enterprise-Id", "1"),
        }
        match cred.domain.as_deref().filter(|s| !s.is_empty()) {
            Some(domain) => set_header(headers, "X-Domain", domain),
            None => set_header(headers, "X-No-Department-Info", "1"),
        }
    }

    if is_chat_path(path_only) {
        // Usage attribution headers sent by the official desktop client.
        set_header_if_absent(headers, "X-Agent-Purpose", "conversation");
        set_header_if_absent(headers, "X-IDE-Name", "WorkBuddy");
        set_header_if_absent(headers, "X-IDE-Type", "WorkBuddy");
        set_header_if_absent(headers, "X-IDE-Version", WORKBUDDY_CLIENT_VERSION);
        set_header_if_absent(headers, "X-Product", "WorkBuddy");
        set_header_if_absent(headers, "Accept", "application/json, text/event-stream");

        // Session / trace headers expected by the WorkBuddy gateway.
        if !has_header(headers, "X-Conversation-Request-ID") {
            let request_id = random_hex(32);
            set_header_if_absent(headers, "X-Conversation-ID", &request_id);
            set_header_if_absent(headers, "X-Conversation-Request-ID", &request_id);
            set_header_if_absent(headers, "X-Root-Request-ID", &request_id);
            if !has_header(headers, "X-Trace-ID") {
                set_header(headers, "X-Trace-ID", &request_id);
            }
            if !has_header(headers, "X-B3-TraceId") {
                set_header(headers, "X-B3-TraceId", &request_id);
            }
            set_header_if_absent(headers, "X-B3-Sampled", "1");
        } else if !has_header(headers, "X-Conversation-ID") {
            let conv = random_hex(32);
            set_header(headers, "X-Conversation-ID", &conv);
        }
        if !has_header(headers, "X-Conversation-Message-ID") {
            let message_id = random_hex(32);
            set_header(headers, "X-Conversation-Message-ID", &message_id);
            set_header_if_absent(headers, "X-Request-ID", &message_id);
            if !has_header(headers, "X-B3-SpanId") {
                set_header(headers, "X-B3-SpanId", &message_id[..16]);
            }
        } else if !has_header(headers, "X-B3-SpanId") {
            if let Some(message_id) = header_value(headers, "X-Conversation-Message-ID") {
                let span: String = message_id.chars().take(16).collect();
                if !span.is_empty() {
                    set_header(headers, "X-B3-SpanId", &span);
                }
            }
        }
    } else if !has_header(headers, "Accept") {
        set_header(headers, "Accept", "application/json");
    }
}

fn is_chat_path(path_only: &str) -> bool {
    let p = path_only.trim_end_matches('/');
    p.ends_with("/chat/completions")
}

fn derive_stable_id(uid: &str, purpose: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"workbuddy-proxy:");
    hasher.update(purpose.as_bytes());
    hasher.update(b":");
    hasher.update(uid.as_bytes());
    let digest = hasher.finalize();
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(len: usize) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut out = String::with_capacity(len + 64);
    let mut round = 0u64;
    while out.len() < len {
        let mut hasher = Sha256::new();
        hasher.update((now_ms() as u64).to_be_bytes());
        hasher.update(std::process::id().to_le_bytes());
        hasher.update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
        hasher.update(round.to_le_bytes());
        let digest = hasher.finalize();
        for byte in digest {
            out.push_str(&format!("{byte:02x}"));
        }
        round = round.wrapping_add(1);
    }
    out.truncate(len);
    out
}

fn build_upstream_url(base: &str, path_and_query: &str) -> String {
    let base = base.trim_end_matches('/');
    if path_and_query.starts_with('/') {
        format!("{base}{path_and_query}")
    } else {
        format!("{base}/{path_and_query}")
    }
}

// ============================================================
// Protocol translation: OpenAI chat.completions + Anthropic Messages
// ============================================================

struct ChannelReader {
    rx: Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.pos < self.buf.len() {
                let n = (self.buf.len() - self.pos).min(out.len());
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            match self.rx.recv() {
                Ok(chunk) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    self.buf = chunk;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
    }
}

fn relay_stream(
    request: Request,
    upstream: Box<dyn Read + Send + Sync>,
    cors: bool,
    requested_model: &str,
) {
    let (tx, rx): (Sender<Vec<u8>>, Receiver<Vec<u8>>) = mpsc::channel();
    thread::spawn(move || {
        let reader = BufReader::new(upstream);
        let mut done_sent = false;
        for line in reader.split(b'\n') {
            let Ok(line) = line else { break };
            let text = String::from_utf8_lossy(&line);
            let trimmed = text.trim_end_matches('\r').trim();
            if trimmed.is_empty() || trimmed.starts_with(':') {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("data:") {
                let payload = rest.trim();
                if payload == "[DONE]" {
                    let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                    done_sent = true;
                    break;
                }
                if payload.contains("\"code\":") && payload.contains("\"msg\":") && !payload.contains("choices") {
                    // Upstream business error wrapped in an event.
                    let err = json!({"error": {"message": payload, "type": "upstream_error", "code": null}});
                    let _ = tx.send(format!("data: {err}\n\n").into_bytes());
                    let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                    done_sent = true;
                    break;
                }
                // Open WebUI / some clients like to see the requested model echoed; keep upstream chunk as-is.
                let _ = tx.send(format!("data: {payload}\n\n").into_bytes());
            }
        }
        if !done_sent {
            let _ = tx.send(b"data: [DONE]\n\n".to_vec());
        }
    });

    let reader = ChannelReader {
        rx,
        buf: Vec::new(),
        pos: 0,
    };
    let mut headers = Vec::new();
    if cors {
        headers.extend(cors_headers());
    }
    for (k, v) in [
        ("Content-Type", "text/event-stream; charset=utf-8"),
        ("Cache-Control", "no-cache"),
        ("X-Accel-Buffering", "no"),
    ] {
        if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            headers.push(h);
        }
    }
    let mut response = tiny_http::Response::new(
        tiny_http::StatusCode(200),
        headers.clone(),
        reader,
        None,
        None,
    );
    // Drop the default Content-Type that tiny_http adds if it conflicts: our header list above wins.
    let _ = &mut response;
    let _ = requested_model;
    let _ = request.respond(response);
}


#[derive(Debug, Default, Clone)]
struct ToolCallAcc {
    id: String,
    kind: String,
    name: String,
    arguments: String,
}

#[derive(Debug, Default, Clone)]
struct Aggregated {
    id: String,
    model: String,
    created: u64,
    content: String,
    reasoning: String,
    finish_reason: String,
    usage: Value,
    role: String,
    tools: BTreeMap<u64, ToolCallAcc>,
}

impl Aggregated {
    fn finish_or_stop(&self) -> String {
        if self.finish_reason.is_empty() {
            "stop".to_string()
        } else {
            self.finish_reason.clone()
        }
    }
}

/// Fold one upstream `chat.completion.chunk`-style object into the accumulator.
fn fold_upstream_chunk(agg: &mut Aggregated, chunk: &Value) -> std::result::Result<(), String> {
    if let Some(err) = chunk.get("error") {
        if !err.is_null() {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| err.to_string());
            return Err(msg);
        }
    }
    if chunk.get("choices").is_none() && (chunk.get("code").is_some() || chunk.get("msg").is_some()) {
        let msg = chunk
            .get("msg")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| chunk.to_string());
        return Err(msg);
    }
    if let Some(s) = chunk.get("id").and_then(Value::as_str) {
        if agg.id.is_empty() {
            agg.id = s.to_string();
        }
    }
    if let Some(s) = chunk.get("model").and_then(Value::as_str) {
        if !s.is_empty() {
            agg.model = s.to_string();
        }
    }
    if let Some(c) = chunk.get("created").and_then(Value::as_u64) {
        agg.created = c;
    }
    if let Some(u) = chunk.get("usage") {
        if !u.is_null() {
            agg.usage = u.clone();
        }
    }
    let Some(choice) = chunk.get("choices").and_then(|c| c.get(0)) else {
        return Ok(());
    };
    if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
        if !fr.is_empty() {
            agg.finish_reason = fr.to_string();
        }
    }
    let Some(delta) = choice.get("delta") else {
        return Ok(());
    };
    if let Some(r) = delta.get("role").and_then(Value::as_str) {
        if !r.is_empty() {
            agg.role = r.to_string();
        }
    }
    if let Some(c) = delta.get("content").and_then(Value::as_str) {
        agg.content.push_str(c);
    }
    if let Some(r) = delta.get("reasoning_content").and_then(Value::as_str) {
        agg.reasoning.push_str(r);
    }
    if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
            let entry = agg.tools.entry(index).or_default();
            if let Some(cid) = call.get("id").and_then(Value::as_str) {
                if !cid.is_empty() {
                    entry.id = cid.to_string();
                }
            }
            if let Some(t) = call.get("type").and_then(Value::as_str) {
                if !t.is_empty() {
                    entry.kind = t.to_string();
                }
            }
            if let Some(func) = call.get("function") {
                if let Some(name) = func.get("name").and_then(Value::as_str) {
                    if !name.is_empty() && entry.name != name {
                        // Some upstreams stream the name once, others repeat the full name.
                        if entry.name.is_empty() || name.starts_with(&entry.name) {
                            entry.name = name.to_string();
                        } else if !entry.name.ends_with(name) {
                            entry.name.push_str(name);
                        }
                    }
                }
                if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                    entry.arguments.push_str(args);
                }
            }
        }
    }
    Ok(())
}

/// Read an upstream SSE stream and aggregate all chunks into one result.
fn collect_upstream(reader: impl BufRead) -> std::result::Result<Aggregated, String> {
    let mut agg = Aggregated::default();
    for line in reader.split(b'\n') {
        let Ok(line) = line else { break };
        let text = String::from_utf8_lossy(&line);
        let trimmed = text.trim_end_matches('\r').trim();
        let Some(rest) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = rest.trim();
        if payload.is_empty() {
            continue;
        }
        if payload == "[DONE]" {
            break;
        }
        let Ok(chunk) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        fold_upstream_chunk(&mut agg, &chunk)?;
    }
    Ok(agg)
}

fn tools_to_openai(agg: &Aggregated) -> Vec<Value> {
    agg.tools
        .values()
        .map(|call| {
            let id = if call.id.is_empty() {
                format!("call_{}", rand_hex(12))
            } else {
                call.id.clone()
            };
            let kind = if call.kind.is_empty() {
                "function"
            } else {
                call.kind.as_str()
            };
            json!({
                "id": id,
                "type": kind,
                "function": {"name": call.name, "arguments": call.arguments}
            })
        })
        .collect()
}

fn to_openai_response(agg: &Aggregated, requested_model: &str) -> Value {
    let mut message = serde_json::Map::new();
    message.insert(
        "role".to_string(),
        Value::String(if agg.role.is_empty() {
            "assistant".to_string()
        } else {
            agg.role.clone()
        }),
    );
    let tools = tools_to_openai(agg);
    if agg.content.is_empty() && !tools.is_empty() {
        message.insert("content".to_string(), Value::Null);
    } else {
        message.insert("content".to_string(), Value::String(agg.content.clone()));
    }
    if !agg.reasoning.is_empty() {
        message.insert(
            "reasoning_content".to_string(),
            Value::String(agg.reasoning.clone()),
        );
    }
    if !tools.is_empty() {
        message.insert("tool_calls".to_string(), Value::Array(tools));
    }
    let id = if agg.id.is_empty() {
        format!("chatcmpl-{}", rand_hex(12))
    } else {
        agg.id.clone()
    };
    let model = if agg.model.is_empty() {
        requested_model.to_string()
    } else {
        agg.model.clone()
    };
    json!({
        "id": id,
        "object": "chat.completion",
        "created": agg.created,
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "logprobs": null,
            "finish_reason": agg.finish_or_stop(),
        }],
        "usage": agg.usage,
    })
}

fn aggregate_stream(
    request: Request,
    upstream: Box<dyn Read + Send + Sync>,
    requested_model: &str,
    cors: bool,
) -> Result<()> {
    let reader = BufReader::new(upstream);
    match collect_upstream(reader) {
        Ok(agg) => respond_json(request, 200, &to_openai_response(&agg, requested_model), cors),
        Err(err) => respond_json(
            request,
            502,
            &openai_error(&format!("上游返回错误: {err}"), "upstream_error", None),
            cors,
        ),
    }
}


// ============================================================
// Anthropic Messages API translation
// ============================================================

fn anthropic_error(message: &str, kind: &str) -> Value {
    json!({"type": "error", "error": {"type": kind, "message": message}})
}

/// Extract a human-readable message from an upstream error payload (could be
/// OpenAI-style `{error:{message}}`, Tencent-style `{code,msg}` or plain text).
fn upstream_error_message(status: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(m) = v.pointer("/error/message").and_then(Value::as_str) {
            return m.to_string();
        }
        if let Some(m) = v.get("msg").and_then(Value::as_str) {
            return m.to_string();
        }
        if let Some(m) = v.get("message").and_then(Value::as_str) {
            return m.to_string();
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        format!("Upstream returned HTTP {status}")
    } else {
        format!(
            "Upstream returned HTTP {status}: {}",
            trimmed.chars().take(500).collect::<String>()
        )
    }
}

fn rand_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    let _ = getrandom::getrandom(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn anthropic_error_type(status: u16) -> &'static str {
    match status {
        400 | 422 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        529 | 503 => "overloaded_error",
        _ => "api_error",
    }
}

fn anthropic_system_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|b| {
                if b.get("type").and_then(Value::as_str).unwrap_or("text") == "text" {
                    b.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn anthropic_image_url(block: &Value) -> Option<String> {
    if block.get("type").and_then(Value::as_str) == Some("image") {
        if let Some(url) = block.get("url").and_then(Value::as_str) {
            return Some(url.to_string());
        }
    }
    let source = block.get("source")?;
    match source.get("type").and_then(Value::as_str) {
        Some("base64") => {
            let media = source
                .get("media_type")
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            let data = source.get("data").and_then(Value::as_str)?;
            Some(format!("data:{media};base64,{data}"))
        }
        Some("url") => source.get("url").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
}

fn anthropic_tool_result_text(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|it| it.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) if !other.is_null() => other.to_string(),
        _ => String::new(),
    }
}

/// Translate an Anthropic `/v1/messages` request into an OpenAI chat.completions request.
/// Returns `(openai_body, requested_model, client_wants_stream)`.
fn anthropic_to_openai(body: &Value, cfg: &ProxyConfig) -> std::result::Result<(Value, String, bool), String> {
    let obj = body
        .as_object()
        .ok_or_else(|| "request body must be a JSON object".to_string())?;
    let messages = obj
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| "messages must be an array".to_string())?;
    if messages.is_empty() {
        return Err("messages must not be empty".to_string());
    }
    let requested_model = obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let model = if cfg.models.iter().any(|m| m.id == requested_model) {
        requested_model.clone()
    } else {
        cfg.default_model.clone()
    };
    let wants_stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let mut out_messages: Vec<Value> = Vec::new();
    if let Some(system) = obj.get("system") {
        let text = anthropic_system_text(system);
        if !text.is_empty() {
            out_messages.push(json!({"role": "system", "content": text}));
        }
    }

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        let content = msg.get("content").cloned().unwrap_or(Value::Null);
        match role {
            "assistant" => {
                if let Some(text) = content.as_str() {
                    out_messages.push(json!({"role": "assistant", "content": text}));
                    continue;
                }
                let Some(blocks) = content.as_array() else { continue };
                let mut text = String::new();
                let mut calls: Vec<Value> = Vec::new();
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = block.get("text").and_then(Value::as_str) {
                                text.push_str(t);
                            }
                        }
                        Some("tool_use") => {
                            let id = block
                                .get("id")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("call_{}", rand_hex(8)));
                            let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                            let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                            calls.push(json!({
                                "id": id,
                                "type": "function",
                                "function": {"name": name, "arguments": input.to_string()}
                            }));
                        }
                        _ => {}
                    }
                }
                if text.is_empty() && calls.is_empty() {
                    continue;
                }
                let mut m = json!({"role": "assistant"});
                if text.is_empty() {
                    m["content"] = Value::Null;
                } else {
                    m["content"] = Value::String(text);
                }
                if !calls.is_empty() {
                    m["tool_calls"] = Value::Array(calls);
                }
                out_messages.push(m);
            }
            "user" => {
                if let Some(text) = content.as_str() {
                    out_messages.push(json!({"role": "user", "content": text}));
                    continue;
                }
                let Some(blocks) = content.as_array() else { continue };
                let mut tool_messages: Vec<Value> = Vec::new();
                let mut text_only = String::new();
                let mut has_image = false;
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = block.get("text").and_then(Value::as_str) {
                                text_only.push_str(t);
                            }
                        }
                        Some("image") => {
                            if anthropic_image_url(block).is_some() {
                                has_image = true;
                            }
                        }
                        Some("tool_result") => {
                            let id = block
                                .get("tool_use_id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            tool_messages.push(json!({
                                "role": "tool",
                                "tool_call_id": id,
                                "content": anthropic_tool_result_text(block)
                            }));
                        }
                        _ => {}
                    }
                }
                for tm in tool_messages {
                    out_messages.push(tm);
                }
                if has_image {
                    // Keep the original order of text/image blocks.
                    let mut ordered: Vec<Value> = Vec::new();
                    for block in blocks {
                        match block.get("type").and_then(Value::as_str) {
                            Some("text") => {
                                if let Some(t) = block.get("text").and_then(Value::as_str) {
                                    ordered.push(json!({"type": "text", "text": t}));
                                }
                            }
                            Some("image") => {
                                if let Some(url) = anthropic_image_url(block) {
                                    ordered.push(json!({"type": "image_url", "image_url": {"url": url}}));
                                }
                            }
                            _ => {}
                        }
                    }
                    out_messages.push(json!({"role": "user", "content": ordered}));
                } else if !text_only.is_empty() {
                    out_messages.push(json!({"role": "user", "content": text_only}));
                }
            }
            _ => {}
        }
    }

    let mut oa = serde_json::Map::new();
    oa.insert("model".to_string(), Value::String(model));
    oa.insert("messages".to_string(), Value::Array(out_messages));
    oa.insert("stream".to_string(), Value::Bool(true));
    for key in ["max_tokens", "temperature", "top_p"] {
        if let Some(v) = obj.get(key) {
            if !v.is_null() {
                oa.insert(key.to_string(), v.clone());
            }
        }
    }
    if let Some(stops) = obj.get("stop_sequences") {
        if stops.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
            oa.insert("stop".to_string(), stops.clone());
        }
    }
    if let Some(tools) = obj.get("tools").and_then(Value::as_array) {
        let mapped: Vec<Value> = tools
            .iter()
            .filter_map(|t| {
                let name = t.get("name").and_then(Value::as_str)?;
                let mut func = serde_json::Map::new();
                func.insert("name".to_string(), Value::String(name.to_string()));
                if let Some(desc) = t.get("description").and_then(Value::as_str) {
                    func.insert("description".to_string(), Value::String(desc.to_string()));
                }
                func.insert(
                    "parameters".to_string(),
                    t.get("input_schema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                );
                Some(json!({"type": "function", "function": Value::Object(func)}))
            })
            .collect();
        if !mapped.is_empty() {
            oa.insert("tools".to_string(), Value::Array(mapped));
        }
    }
    if let Some(choice) = obj.get("tool_choice") {
        let mapped = match choice.get("type").and_then(Value::as_str) {
            Some("auto") => Some(json!("auto")),
            Some("any") => Some(json!("required")),
            Some("none") => Some(json!("none")),
            Some("tool") => choice
                .get("name")
                .and_then(Value::as_str)
                .map(|name| json!({"type": "function", "function": {"name": name}})),
            _ => None,
        };
        if let Some(m) = mapped {
            oa.insert("tool_choice".to_string(), m);
        }
        if choice
            .get("disable_parallel_tool_use")
            .and_then(Value::as_bool)
            == Some(true)
        {
            oa.insert("parallel_tool_calls".to_string(), Value::Bool(false));
        }
    }
    Ok((Value::Object(oa), requested_model, wants_stream))
}

fn finish_reason_to_anthropic(reason: &str) -> &'static str {
    match reason {
        "length" => "max_tokens",
        "tool_calls" | "function_call" => "tool_use",
        _ => "end_turn",
    }
}

fn usage_from_value(usage: &Value, key: &str) -> u64 {
    usage.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn anthropic_usage(usage: &Value) -> Value {
    json!({
        "input_tokens": usage_from_value(usage, "prompt_tokens"),
        "output_tokens": usage_from_value(usage, "completion_tokens"),
        "cache_read_input_tokens": usage_from_value(usage, "prompt_cache_hit_tokens"),
    })
}

fn tool_input_from_arguments(args: &str) -> Value {
    if args.trim().is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(args) {
        Ok(v) if v.is_object() => v,
        _ => json!({"__raw_arguments": args}),
    }
}

fn to_anthropic_response(agg: &Aggregated, requested_model: &str) -> Value {
    let mut content: Vec<Value> = Vec::new();
    if !agg.content.is_empty() {
        content.push(json!({"type": "text", "text": agg.content}));
    }
    for (idx, call) in &agg.tools {
        let id = if call.id.is_empty() {
            format!("toolu_{}_{}", idx, rand_hex(8))
        } else {
            call.id.clone()
        };
        content.push(json!({
            "type": "tool_use",
            "id": id,
            "name": call.name,
            "input": tool_input_from_arguments(&call.arguments)
        }));
    }
    if content.is_empty() {
        content.push(json!({"type": "text", "text": ""}));
    }
    let model = if agg.model.is_empty() {
        requested_model.to_string()
    } else {
        agg.model.clone()
    };
    json!({
        "id": format!("msg_{}", rand_hex(12)),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": finish_reason_to_anthropic(&agg.finish_or_stop()),
        "stop_sequence": null,
        "usage": anthropic_usage(&agg.usage),
    })
}


fn anthropic_sse(event: &str, data: &Value) -> Vec<u8> {
    format!("event: {event}\ndata: {data}\n\n").into_bytes()
}

struct ToolStreamState {
    block_index: Option<u64>,
    id: String,
    name: String,
    pending_args: String,
}

fn relay_anthropic_stream(
    request: Request,
    upstream: Box<dyn Read + Send + Sync>,
    requested_model: &str,
    cors: bool,
) {
    let (tx, rx): (Sender<Vec<u8>>, Receiver<Vec<u8>>) = mpsc::channel();
    let requested_model = if requested_model.is_empty() {
        DEFAULT_MODEL.to_string()
    } else {
        requested_model.to_string()
    };
    thread::spawn(move || {
        let reader = BufReader::new(upstream);
        let msg_id = format!("msg_{}", rand_hex(12));
        let _ = tx.send(anthropic_sse(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": msg_id,
                    "type": "message",
                    "role": "assistant",
                    "model": requested_model,
                    "content": [],
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": {"input_tokens": 0, "output_tokens": 0}
                }
            }),
        ));
        let mut next_block: u64 = 0;
        let mut text_block: Option<u64> = None;
        let mut opened_blocks: Vec<u64> = Vec::new();
        let mut tool_states: BTreeMap<u64, ToolStreamState> = BTreeMap::new();
        let mut finish_reason = String::new();
        let mut usage = Value::Null;

        for line in reader.split(b'\n') {
            let Ok(line) = line else { break };
            let text = String::from_utf8_lossy(&line);
            let trimmed = text.trim_end_matches('\r').trim();
            let Some(rest) = trimmed.strip_prefix("data:") else {
                continue;
            };
            let payload = rest.trim();
            if payload.is_empty() {
                continue;
            }
            if payload == "[DONE]" {
                break;
            }
            let Ok(chunk) = serde_json::from_str::<Value>(payload) else {
                continue;
            };
            if let Some(err) = chunk.get("error") {
                if !err.is_null() {
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| err.to_string());
                    let _ = tx.send(anthropic_sse(
                        "error",
                        &anthropic_error(&msg, "api_error"),
                    ));
                    return;
                }
            }
            if chunk.get("choices").is_none()
                && (chunk.get("code").is_some() || chunk.get("msg").is_some())
            {
                let msg = chunk
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("upstream error");
                let _ = tx.send(anthropic_sse(
                    "error",
                    &anthropic_error(msg, "api_error"),
                ));
                return;
            }
            if let Some(u) = chunk.get("usage") {
                if !u.is_null() {
                    usage = u.clone();
                }
            }
            let Some(choice) = chunk.get("choices").and_then(|c| c.get(0)) else {
                continue;
            };
            if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
                if !fr.is_empty() {
                    finish_reason = fr.to_string();
                }
            }
            let Some(delta) = choice.get("delta") else {
                continue;
            };
            if let Some(t) = delta.get("content").and_then(Value::as_str) {
                if !t.is_empty() {
                    let idx = match text_block {
                        Some(i) => i,
                        None => {
                            let i = next_block;
                            next_block += 1;
                            opened_blocks.push(i);
                            text_block = Some(i);
                            let _ = tx.send(anthropic_sse(
                                "content_block_start",
                                &json!({
                                    "type": "content_block_start",
                                    "index": i,
                                    "content_block": {"type": "text", "text": ""}
                                }),
                            ));
                            i
                        }
                    };
                    let _ = tx.send(anthropic_sse(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta",
                            "index": idx,
                            "delta": {"type": "text_delta", "text": t}
                        }),
                    ));
                }
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    let uidx = call.get("index").and_then(Value::as_u64).unwrap_or(0);
                    let state = tool_states.entry(uidx).or_insert_with(|| ToolStreamState {
                        block_index: None,
                        id: String::new(),
                        name: String::new(),
                        pending_args: String::new(),
                    });
                    if let Some(id) = call.get("id").and_then(Value::as_str) {
                        if !id.is_empty() {
                            state.id = id.to_string();
                        }
                    }
                    if let Some(name) = call
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str)
                    {
                        if !name.is_empty() && state.name != name {
                            if state.name.is_empty() || name.starts_with(&state.name) {
                                state.name = name.to_string();
                            } else if !state.name.ends_with(name) {
                                state.name.push_str(name);
                            }
                        }
                    }
                    if let Some(args) = call
                        .get("function")
                        .and_then(|f| f.get("arguments"))
                        .and_then(Value::as_str)
                    {
                        if !args.is_empty() {
                            if state.block_index.is_some() {
                                let bi = state.block_index.unwrap_or(0);
                                let _ = tx.send(anthropic_sse(
                                    "content_block_delta",
                                    &json!({
                                        "type": "content_block_delta",
                                        "index": bi,
                                        "delta": {"type": "input_json_delta", "partial_json": args}
                                    }),
                                ));
                            } else {
                                state.pending_args.push_str(args);
                            }
                        }
                    }
                    if state.block_index.is_none() && !state.name.is_empty() {
                        // Close the text block before opening the first tool_use block.
                        if let Some(tb) = text_block.take() {
                            let _ = tx.send(anthropic_sse(
                                "content_block_stop",
                                &json!({"type": "content_block_stop", "index": tb}),
                            ));
                        }
                        let bi = next_block;
                        next_block += 1;
                        opened_blocks.push(bi);
                        let id = if state.id.is_empty() {
                            format!("toolu_{}", rand_hex(12))
                        } else {
                            state.id.clone()
                        };
                        state.block_index = Some(bi);
                        let _ = tx.send(anthropic_sse(
                            "content_block_start",
                            &json!({
                                "type": "content_block_start",
                                "index": bi,
                                "content_block": {"type": "tool_use", "id": id, "name": state.name, "input": {}}
                            }),
                        ));
                        if !state.pending_args.is_empty() {
                            let pending = std::mem::take(&mut state.pending_args);
                            let _ = tx.send(anthropic_sse(
                                "content_block_delta",
                                &json!({
                                    "type": "content_block_delta",
                                    "index": bi,
                                    "delta": {"type": "input_json_delta", "partial_json": pending}
                                }),
                            ));
                        }
                    }
                }
            }
        }

        // Close the text block if it is still open.
        if let Some(tb) = text_block.take() {
            let _ = tx.send(anthropic_sse(
                "content_block_stop",
                &json!({"type": "content_block_stop", "index": tb}),
            ));
        }
        if opened_blocks.is_empty() {
            // Empty response: emit one empty text block so clients always receive a block.
            let i = next_block;
            let _ = tx.send(anthropic_sse(
                "content_block_start",
                &json!({
                    "type": "content_block_start",
                    "index": i,
                    "content_block": {"type": "text", "text": ""}
                }),
            ));
            let _ = tx.send(anthropic_sse(
                "content_block_stop",
                &json!({"type": "content_block_stop", "index": i}),
            ));
        }
        // Close tool_use blocks (text blocks were closed above or when tools started).
        for idx in &opened_blocks {
            if tool_states.values().any(|s| s.block_index == Some(*idx)) {
                let _ = tx.send(anthropic_sse(
                    "content_block_stop",
                    &json!({"type": "content_block_stop", "index": idx}),
                ));
            }
        }

        let stop_reason = finish_reason_to_anthropic(if finish_reason.is_empty() {
            "stop"
        } else {
            finish_reason.as_str()
        });
        let _ = tx.send(anthropic_sse(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": {"stop_reason": stop_reason, "stop_sequence": null},
                "usage": anthropic_usage(&usage)
            }),
        ));
        let _ = tx.send(anthropic_sse("message_stop", &json!({"type": "message_stop"})));
    });

    let reader = ChannelReader {
        rx,
        buf: Vec::new(),
        pos: 0,
    };
    let mut headers = Vec::new();
    if cors {
        headers.extend(cors_headers());
    }
    for (k, v) in [
        ("Content-Type", "text/event-stream; charset=utf-8"),
        ("Cache-Control", "no-cache"),
        ("X-Accel-Buffering", "no"),
    ] {
        if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            headers.push(h);
        }
    }
    let response = tiny_http::Response::new(
        tiny_http::StatusCode(200),
        headers,
        reader,
        None,
        None,
    );
    let _ = request.respond(response);
}

// ============================================================
// Tests
// ============================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn normalizes_request_paths() {
        assert_eq!(normalize_request_path("/v1/models?x=1"), "/v1/models?x=1");
        assert_eq!(normalize_request_path("v1/models"), "/v1/models");
        assert_eq!(normalize_request_path(""), "/");
        assert_eq!(
            normalize_request_path("http://example.com/v2/chat/completions?a=b"),
            "/v2/chat/completions?a=b"
        );
        assert_eq!(normalize_request_path("https://example.com"), "/");
    }

    #[test]
    fn joins_upstream_urls() {
        assert_eq!(
            build_upstream_url("https://copilot.tencent.com/", "/v2/chat/completions"),
            "https://copilot.tencent.com/v2/chat/completions"
        );
        assert_eq!(
            build_upstream_url("https://example.com/base/", "/v1/models?x=1"),
            "https://example.com/base/v1/models?x=1"
        );
    }

    #[test]
    fn detects_chat_paths() {
        assert!(is_chat_path("/v2/chat/completions"));
        assert!(is_chat_path("/chat/completions/"));
        assert!(is_chat_path("/console/chat/completions"));
        assert!(!is_chat_path("/v2/enterprises/personal/models"));
        assert!(!is_chat_path("/v2/chat/completions/extra"));
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret1"));
    }

    #[test]
    fn client_auth_accepts_bearer_and_x_api_key() {
        let cfg = ProxyConfig::default();
        let auth = vec![("Authorization".to_string(), "Bearer local-key".to_string())];
        assert!(client_authorized(&auth, "local-key", &cfg));
        assert!(!client_authorized(&auth, "other-key", &cfg));
        let xkey = vec![("x-api-key".to_string(), "local-key".to_string())];
        assert!(client_authorized(&xkey, "local-key", &cfg));
        let raw = vec![("Authorization".to_string(), "local-key".to_string())];
        assert!(client_authorized(&raw, "local-key", &cfg));
        assert!(!client_authorized(&[], "local-key", &cfg));
    }

    #[test]
    fn parse_extra_header_requires_colon() {
        assert_eq!(
            ProxyConfig::parse_extra_header("X-Test: hello: world").unwrap(),
            ("X-Test".to_string(), "hello: world".to_string())
        );
        assert!(ProxyConfig::parse_extra_header("X-Test").is_err());
        assert!(ProxyConfig::parse_extra_header("Bad Name: value").is_err());
        assert!(ProxyConfig::parse_extra_header("X-Test: bad\r\nvalue").is_err());
    }

    #[test]
    fn stable_ids_are_deterministic_and_distinct() {
        let a = derive_stable_id("uid-1", "machine");
        let b = derive_stable_id("uid-1", "machine");
        let c = derive_stable_id("uid-1", "session");
        assert_eq!(a, b);
        assert_eq!(a.len(), 32);
        assert_ne!(a, c);
        let hex = random_hex(32);
        assert_eq!(hex.len(), 32);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn default_config_validates_key_up_front() {
        let mut cfg = ProxyConfig::default();
        cfg.targets.push(ProxyAuthTarget {
            label: "test".to_string(),
            auth_path: PathBuf::from("nonexistent"),
        });
        // Missing key is reported before touching the filesystem.
        let err = cfg.validate().unwrap_err().to_string();
        assert!(err.contains("密钥"), "unexpected error: {err}");
        cfg.key = "Sik9U5aXhCdwTVEwsEySDOmDoB9r9ntFxHF1fst9LQI=".to_string();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn fallback_models_are_present() {
        let models = load_product_models();
        assert!(!models.is_empty());
        assert!(models.iter().any(|m| m.id == DEFAULT_MODEL) || models.len() > 3);
    }

    #[test]
    fn token_info_from_decrypted_shape() {
        let v = json!({
            "auth": {"accessToken": "tok", "expiresAt": 123},
            "account": {"uid": "u1", "nickname": "n"}
        });
        let t = token_from_decrypted(&v).unwrap();
        assert_eq!(t.access_token, "tok");
        assert_eq!(t.uid, "u1");
        assert_eq!(t.expires_at_ms, Some(123));
    }

    #[test]
    fn collect_upstream_aggregates_text_tools_and_usage() {
        let sse = concat!(
            "data: {\"id\":\"cmb-1\",\"model\":\"deepseek-v4.1-flash\",\"created\":5,\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"正在查\"},\"finish_reason\":\"\"}]}\n\n",
            "data: {\"id\":\"cmb-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"询\"},\"finish_reason\":\"\"}]}\n\n",
            "data: {\"id\":\"cmb-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\":\"}}]},\"finish_reason\":\"\"}]}\n\n",
            "data: {\"id\":\"cmb-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"\",\"arguments\":\"\\\"Beijing\\\"}\"}}]},\"finish_reason\":\"\"}]}\n\n",
            "data: {\"id\":\"cmb-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":4,\"total_tokens\":12}}\n\n",
            "data: [DONE]\n\n"
        );
        let agg = collect_upstream(BufReader::new(Cursor::new(sse.as_bytes()))).unwrap();
        assert_eq!(agg.content, "正在查询");
        assert_eq!(agg.finish_or_stop(), "tool_calls");
        assert_eq!(agg.tools.len(), 1);
        let call = agg.tools.get(&0).unwrap();
        assert_eq!(call.name, "get_weather");
        assert_eq!(call.arguments, "{\"city\":\"Beijing\"}");

        let openai = to_openai_response(&agg, "gpt-4o");
        assert_eq!(openai["model"], "deepseek-v4.1-flash");
        assert_eq!(openai["choices"][0]["message"]["content"], "正在查询");
        assert_eq!(
            openai["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "get_weather"
        );

        let anthropic = to_anthropic_response(&agg, "claude-sonnet-4-5");
        assert_eq!(anthropic["type"], "message");
        assert_eq!(anthropic["stop_reason"], "tool_use");
        assert_eq!(anthropic["content"][0]["type"], "text");
        assert_eq!(anthropic["content"][1]["type"], "tool_use");
        assert_eq!(anthropic["content"][1]["input"]["city"], "Beijing");
        assert_eq!(anthropic["usage"]["input_tokens"], 8);
        assert_eq!(anthropic["usage"]["output_tokens"], 4);
    }

    #[test]
    fn anthropic_request_is_translated_to_openai() {
        let cfg = ProxyConfig::new("tok".into(), "uid".into());
        let body = json!({
            "model": "claude-sonnet-4-5",
            "max_tokens": 512,
            "temperature": 0.2,
            "system": [{"type": "text", "text": "You are helpful."}],
            "stop_sequences": ["END"],
            "messages": [
                {"role": "user", "content": "What is the weather?"},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "Let me check."},
                    {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "Beijing"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": [{"type": "text", "text": "Sunny"}]},
                    {"type": "text", "text": "Thanks"}
                ]}
            ],
            "tools": [{
                "name": "get_weather",
                "description": "Get weather",
                "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}}
            }],
            "tool_choice": {"type": "auto"},
            "stream": false
        });
        let (oa, requested, stream) = anthropic_to_openai(&body, &cfg).unwrap();
        assert_eq!(requested, "claude-sonnet-4-5");
        assert!(!stream);
        // Unknown model name falls back to the configured default and always streams upstream.
        assert_eq!(oa["model"], cfg.default_model);
        assert_eq!(oa["stream"], true);
        assert_eq!(oa["max_tokens"], 512);
        assert_eq!(oa["stop"], json!(["END"]));
        let msgs = oa["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[0]["content"], "You are helpful.");
        assert_eq!(msgs[1]["role"], "user");
        assert_eq!(msgs[2]["role"], "assistant");
        assert_eq!(msgs[2]["content"], "Let me check.");
        assert_eq!(msgs[2]["tool_calls"][0]["id"], "toolu_1");
        assert_eq!(
            msgs[2]["tool_calls"][0]["function"]["arguments"],
            "{\"city\":\"Beijing\"}"
        );
        assert_eq!(msgs[3]["role"], "tool");
        assert_eq!(msgs[3]["tool_call_id"], "toolu_1");
        assert_eq!(msgs[3]["content"], "Sunny");
        assert_eq!(msgs[4]["role"], "user");
        assert_eq!(msgs[4]["content"], "Thanks");
        assert_eq!(oa["tools"][0]["type"], "function");
        assert_eq!(oa["tools"][0]["function"]["name"], "get_weather");
        assert_eq!(oa["tool_choice"], "auto");
    }

    #[test]
    fn anthropic_request_rejects_invalid_and_maps_tool_choice() {
        let cfg = ProxyConfig::new("tok".into(), "uid".into());
        assert!(anthropic_to_openai(&json!({}), &cfg).is_err());
        assert!(anthropic_to_openai(&json!({"messages": []}), &cfg).is_err());
        let body = json!({
            "model": cfg.default_model,
            "messages": [{"role": "user", "content": "hi"}],
            "tool_choice": {"type": "tool", "name": "lookup", "disable_parallel_tool_use": true}
        });
        let (oa, _, stream) = anthropic_to_openai(&body, &cfg).unwrap();
        assert!(!stream);
        assert_eq!(oa["tool_choice"]["function"]["name"], "lookup");
        assert_eq!(oa["parallel_tool_calls"], false);
    }

    #[test]
    fn finish_reason_mapping_for_anthropic() {
        assert_eq!(finish_reason_to_anthropic("stop"), "end_turn");
        assert_eq!(finish_reason_to_anthropic("length"), "max_tokens");
        assert_eq!(finish_reason_to_anthropic("tool_calls"), "tool_use");
        assert_eq!(finish_reason_to_anthropic(""), "end_turn");
    }
}
