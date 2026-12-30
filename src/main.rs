// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use serde_json::Value;
use workbuddy_migrate::*;

#[derive(Parser, Debug)]
#[command(name = "workbuddy-migrate", version, about = "WorkBuddy login credential migration and multi-account manager")]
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
    /// Restore a previous auth file from backup history
    Restore(RestoreArgs),
    /// Verify backup structure and optionally validate token expiry
    Verify(VerifyArgs),
    /// Decrypt encrypted auth fields and write readable JSON
    Decrypt(DecryptArgs),
    /// Manage saved accounts (multi-account store + encrypted vault)
    Accounts(AccountsArgs),
    /// Start a local OpenAI-compatible reverse proxy backed by WorkBuddy login
    Proxy(ProxyArgs),
    /// Launch the graphical interface (workbuddy-gui.exe)
    Gui,
}

#[derive(Parser, Debug)]
struct ProxyArgs {
    /// Listen address (host:port); defaults to WORKBUDDY_PROXY_LISTEN or 127.0.0.1:8787
    #[arg(long)]
    listen: Option<String>,
    /// Legacy shorthand: listen port on 127.0.0.1 (used when --listen is absent)
    #[arg(long)]
    port: Option<u16>,
    /// Listen host used together with --port (default 127.0.0.1)
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    /// Upstream origin for pass-through; translation endpoints append /v2/chat/completions
    #[arg(long)]
    upstream: Option<String>,
    /// Base64 at-rest key used to decrypt the login file; defaults to WORKBUDDY_AT_REST_KEY
    #[arg(long)]
    key: Option<String>,
    /// Use the current login from this WorkBuddy config dir instead of the default
    #[arg(long)]
    config_dir: Option<PathBuf>,
    /// Source kind for the local login: workbuddy or workbuddy-ai
    #[arg(long, default_value = "workbuddy")]
    kind: String,
    /// Use a saved account (id or label) instead of the current login
    #[arg(long)]
    account: Option<String>,
    /// Round-robin over all saved accounts
    #[arg(long)]
    rotate: bool,
    /// Accounts store directory
    #[arg(long)]
    accounts_dir: Option<PathBuf>,
    /// Master password when the account store is encrypted
    #[arg(long)]
    vault_password: Option<String>,
    /// Local API key clients must send (Authorization: Bearer or x-api-key)
    #[arg(long)]
    api_key: Option<String>,
    /// Header clients use to present the local API key
    #[arg(long, default_value = "Authorization")]
    api_key_header: String,
    /// Prefix expected before the local API key
    #[arg(long, default_value = "Bearer ")]
    api_key_prefix: String,
    /// Header profile: workbuddy (official client-like headers) or generic
    #[arg(long, default_value = "workbuddy")]
    profile: String,
    /// Upstream region: cn or global
    #[arg(long, default_value = "cn")]
    region: String,
    /// Upstream header that receives the access token
    #[arg(long, default_value = "Authorization")]
    auth_header: String,
    /// Prefix for the upstream auth header
    #[arg(long, default_value = "Bearer ")]
    auth_prefix: String,
    /// Extra upstream header, repeatable: --header "Name: Value"
    #[arg(long = "header", value_name = "NAME: VALUE")]
    headers: Vec<String>,
    /// Idle timeout for upstream responses in seconds
    #[arg(long, default_value_t = 900)]
    timeout: u64,
    /// Upstream connect timeout in seconds
    #[arg(long, default_value_t = 15)]
    connect_timeout: u64,
    /// Maximum accepted request body size in MiB
    #[arg(long, default_value_t = 64)]
    max_body_mb: u64,
    /// Disable CORS headers and OPTIONS handling
    #[arg(long)]
    no_cors: bool,
    /// Print one log line per proxied request
    #[arg(long)]
    verbose: bool,
    /// Model used when a client requests an unknown model name
    #[arg(long)]
    default_model: Option<String>,
    /// Only print available models and exit
    #[arg(long)]
    list_models: bool,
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
    /// Backup directory or auth file path (ignored when --account is used)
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
    /// Install from a saved account (id or label)
    #[arg(long)]
    account: Option<String>,
    /// Accounts store directory (default: WORKBUDDY_ACCOUNTS_DIR or beside the exe)
    #[arg(long)]
    accounts_dir: Option<PathBuf>,
    /// Master password when the account store is encrypted (or WORKBUDDY_VAULT_PASSWORD)
    #[arg(long)]
    vault_password: Option<String>,
    /// Allow overwriting the target login file without archiving the previous one
    #[arg(long, hide = true)]
    no_backup: bool,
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
    /// Restore from a specific backup file instead of the latest .bak
    #[arg(long)]
    backup_file: Option<PathBuf>,
    /// List available backups for the target and exit
    #[arg(long)]
    list: bool,
}

#[derive(Parser, Debug)]
struct VerifyArgs {
    /// Backup directory or auth file path
    #[arg(default_value = "workbuddy-login-backup")]
    path: PathBuf,
    /// Base64 at-rest secret key; defaults to WORKBUDDY_AT_REST_KEY
    #[arg(long)]
    key: Option<String>,
    /// Output machine-readable JSON
    #[arg(long)]
    json: bool,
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

#[derive(Parser, Debug)]
struct AccountsArgs {
    #[command(subcommand)]
    command: AccountsCmd,
}

#[derive(Args, Debug, Clone)]
struct VaultArgs {
    /// Accounts store directory
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Master password (or WORKBUDDY_VAULT_PASSWORD)
    #[arg(long)]
    vault_password: Option<String>,
}

impl VaultArgs {
    fn dir(&self) -> PathBuf {
        self.dir.clone().unwrap_or_else(default_accounts_dir)
    }
    fn key(&self, dir: &Path) -> Result<Option<[u8; 32]>> {
        unlock_for_cli(dir, self.vault_password.as_deref())
    }
}

fn password_from_env(arg: Option<&str>) -> Option<String> {
    arg.map(str::to_string)
        .or_else(|| env::var("WORKBUDDY_VAULT_PASSWORD").ok())
        .filter(|s| !s.trim().is_empty())
}

fn unlock_for_cli(dir: &Path, password: Option<&str>) -> Result<Option<[u8; 32]>> {
    if !vault_enabled(dir) {
        return Ok(None);
    }
    if let Some(pw) = password_from_env(password) {
        return Ok(Some(unlock_vault_password(dir, &pw)?));
    }
    if let Some(k) = try_unlock_vault(dir) {
        return Ok(Some(k));
    }
    bail!("账号库已启用主密码保护：请通过 --vault-password 或环境变量 WORKBUDDY_VAULT_PASSWORD 提供主密码")
}

#[derive(Subcommand, Debug)]
enum AccountsCmd {
    /// List saved accounts
    List {
        #[command(flatten)]
        vault: VaultArgs,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Export current WorkBuddy login as a named account
    Export {
        /// Source WorkBuddy config directory
        #[arg(long)]
        config_dir: Option<PathBuf>,
        #[command(flatten)]
        vault: VaultArgs,
        /// Account label (also used as unique key; same label overwrites)
        #[arg(long)]
        label: String,
        /// Base64 at-rest key to enrich nickname/phone
        #[arg(long)]
        key: Option<String>,
    },
    /// Import an existing backup folder or auth file as a named account
    Import {
        /// Backup directory or auth file path
        path: PathBuf,
        #[command(flatten)]
        vault: VaultArgs,
        /// Account label
        #[arg(long)]
        label: String,
        /// Base64 at-rest key to enrich nickname/phone
        #[arg(long)]
        key: Option<String>,
    },
    /// Remove a saved account
    Remove {
        /// Account id or label
        account: String,
        #[command(flatten)]
        vault: VaultArgs,
    },
    /// Rename a saved account label
    Rename {
        /// Account id or label
        account: String,
        /// New label
        label: String,
        #[command(flatten)]
        vault: VaultArgs,
    },
    /// Delete every saved account (with secure overwrite)
    Clear {
        #[command(flatten)]
        vault: VaultArgs,
        /// Skip confirmation prompt
        #[arg(long)]
        yes: bool,
    },
    /// Enable master-password protection for the account store
    InitVault {
        #[command(flatten)]
        vault: VaultArgs,
        /// Master password to set
        #[arg(long)]
        password: String,
    },
    /// Change the master password
    ChangePassword {
        #[command(flatten)]
        vault: VaultArgs,
        /// New master password
        #[arg(long)]
        new_password: String,
    },
    /// Disable master-password protection and convert back to plain files
    DisableVault {
        #[command(flatten)]
        vault: VaultArgs,
    },
    /// Export the whole account store as an encrypted pack file
    PackExport {
        #[command(flatten)]
        vault: VaultArgs,
        /// Pack output file
        #[arg(long)]
        out: PathBuf,
        /// Encryption password for the pack file
        #[arg(long)]
        password: String,
    },
    /// Import accounts from an encrypted pack file
    PackImport {
        #[command(flatten)]
        vault: VaultArgs,
        /// Pack file path
        #[arg(long)]
        file: PathBuf,
        /// Password used to encrypt the pack file
        #[arg(long)]
        password: String,
    },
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
        Commands::Accounts(args) => cmd_accounts(args),
        Commands::Proxy(args) => cmd_proxy(args),
        Commands::Gui => cmd_gui(),
    }
}

fn cmd_export(args: ExportArgs) -> Result<()> {
    let src_dir = args.config_dir.unwrap_or_else(|| default_config_dir("workbuddy"));
    let out_auth = export_credential(&src_dir, &args.out)?;
    println!("[OK] Exported login credential to: {}", args.out.display());
    println!("     Auth file: {}", out_auth.display());
    Ok(())
}

fn cmd_install(args: InstallArgs) -> Result<()> {
    let target_dir = args
        .target_dir
        .clone()
        .unwrap_or_else(|| default_config_dir(&args.kind));
    if let Some(account) = &args.account {
        let dir = args.accounts_dir.clone().unwrap_or_else(default_accounts_dir);
        let key = unlock_for_cli(&dir, args.vault_password.as_deref())?;
        let materialized = materialize_account(&dir, key.as_ref(), account)?;
        let target_auth = install_credential(
            materialized.path(),
            &target_dir,
            &args.kind,
            args.no_launch,
            |line| println!("{line}"),
        )?;
        println!("[OK] Login credential installed: {}", target_auth.display());
        return Ok(());
    }
    let target_auth = install_credential(
        &args.backup,
        &target_dir,
        &args.kind,
        args.no_launch,
        |line| println!("{line}"),
    )?;
    println!("[OK] Login credential installed: {}", target_auth.display());
    Ok(())
}

fn cmd_restore(args: RestoreArgs) -> Result<()> {
    let target_dir = args.target_dir.unwrap_or_else(|| default_config_dir(&args.kind));
    if args.list {
        let backups = list_backups(&target_dir);
        if backups.is_empty() {
            println!("No backups found for: {}", target_dir.display());
        } else {
            println!("Available backups (newest first):");
            for (i, b) in backups.iter().enumerate() {
                let marker = if i == 0 { " (latest)" } else { "" };
                println!("  {}  {}{marker}", b.file_name().unwrap_or_default().to_string_lossy(), "");
                println!("      {}", b.display());
            }
        }
        return Ok(());
    }
    restore_credential_from(
        &target_dir,
        &args.kind,
        args.backup_file.as_deref(),
        args.launch,
        |line| println!("{line}"),
    )?;
    Ok(())
}

fn cmd_verify(args: VerifyArgs) -> Result<()> {
    let auth_path = resolve_auth_path(&args.path)?;
    let value = read_json(&auth_path)?;
    let meta = inspect_auth(&value)?;

    let key_arg = args.key.or_else(env_key);
    let mut decrypted: Option<Value> = None;
    let mut key_error: Option<String> = None;
    if let Some(key_arg) = &key_arg {
        match parse_at_rest_key(key_arg) {
            Ok((key, kid)) => {
                if meta.key_id.as_deref() != Some(kid.as_str()) {
                    key_error = Some(format!(
                        "key mismatch: backup keyId={}, provided key keyId={}",
                        meta.key_id.as_deref().unwrap_or("?"),
                        kid
                    ));
                } else {
                    let mut d = value.clone();
                    match decrypt_value(&mut d, &key, &kid) {
                        Ok(()) => decrypted = Some(d),
                        Err(e) => key_error = Some(format!("{e:#}")),
                    }
                }
            }
            Err(e) => key_error = Some(format!("{e:#}")),
        }
    }

    if args.json {
        let mut obj = serde_json::json!({
            "path": auth_path,
            "fieldCount": meta.field_count,
            "keyId": meta.key_id,
            "uid": meta.uid,
            "expiresAt": meta.expires_at_ms,
            "refreshExpiresAt": meta.refresh_expires_at_ms,
            "keyCompatible": meta.key_id.as_deref().map(is_known_key_id),
            "decrypted": decrypted.is_some(),
        });
        if let Some(d) = &decrypted {
            obj["nickname"] = d.pointer("/account/nickname").cloned().unwrap_or(Value::Null);
            obj["phone"] = d.pointer("/account/phoneNumber").cloned().unwrap_or(Value::Null);
            for field in ["accessToken", "refreshToken"] {
                if let Some(tok) = d.pointer(&format!("/auth/{field}")).and_then(Value::as_str) {
                    if let Some((payload, status)) = jwt_summary(tok) {
                        obj[field] = serde_json::json!({ "status": status, "exp": payload.get("exp") });
                    }
                }
            }
        }
        if let Some(err) = &key_error {
            obj["keyError"] = Value::String(err.clone());
        }
        println!("{}", serde_json::to_string_pretty(&obj)?);
        return Ok(());
    }

    println!("[OK] Structure valid: {}", auth_path.display());
    println!("     Encrypted fields: {}", meta.field_count);
    println!("     Envelope keyId: {}", meta.key_id.as_deref().unwrap_or("?"));
    if let Some(kid) = meta.key_id.as_deref() {
        if !is_known_key_id(kid) {
            println!("     [WARN] keyId {kid} is not in the known-compatible list (9127dea1b44020a7).");
        }
    }
    if let Some(uid) = &meta.uid {
        println!("     Account uid: {uid}");
    }
    let now = now_ms();
    if let Some(exp) = meta.expires_at_ms {
        let status = if u128::from(exp) > now { "not expired" } else { "EXPIRED" };
        println!("     Access expiry (metadata): {exp} ms ({status})");
    }
    if let Some(exp) = meta.refresh_expires_at_ms {
        let status = if u128::from(exp) > now { "not expired" } else { "EXPIRED" };
        println!("     Refresh expiry (metadata): {exp} ms ({status})");
    }

    if let Some(err) = &key_error {
        println!("     [WARN] Key check failed: {err}");
    } else if let Some(d) = &decrypted {
        println!("[OK] Decryption succeeded with provided key.");
        if let Some(nickname) = d.pointer("/account/nickname").and_then(Value::as_str) {
            println!("     Nickname: {nickname}");
        }
        if let Some(phone) = d.pointer("/account/phoneNumber").and_then(Value::as_str) {
            println!("     Phone: {phone}");
        }
        for field in ["accessToken", "refreshToken"] {
            if let Some(tok) = d.pointer(&format!("/auth/{field}")).and_then(Value::as_str) {
                report_jwt(field, tok);
            }
        }
    } else {
        println!("     Tip: set WORKBUDDY_AT_REST_KEY or pass --key to verify token expiry.");
    }
    Ok(())
}

fn report_jwt(label: &str, token: &str) {
    match jwt_summary(token) {
        Some((payload, status)) => {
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
        None => println!("     {label}: not a JWT"),
    }
}

fn cmd_decrypt(args: DecryptArgs) -> Result<()> {
    let auth_path = resolve_auth_path(&args.path)?;
    let key_arg = args
        .key
        .or_else(env_key)
        .context("missing key: pass --key <base64> or set WORKBUDDY_AT_REST_KEY")?;
    let decrypted = decrypt_auth_file(&auth_path, &key_arg)?;
    let text = serde_json::to_string_pretty(&decrypted)?;
    if let Some(out) = args.out {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(&out, &text)?;
        let _ = Command::new("icacls")
            .arg(&out)
            .args(["/inheritance:r", "/grant:r"])
            .arg(format!("{}:F", whoami()))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        log_line(&format!("decrypted {} -> {}", auth_path.display(), out.display()))?;
        println!("[OK] Decrypted JSON written to: {}", out.display());
        println!("[WARN] The output contains plaintext login tokens. Keep it private and delete it after use.");
    } else {
        eprintln!("[WARN] Output contains plaintext login tokens. Keep it private.");
        println!("{text}");
    }
    Ok(())
}

fn whoami() -> String {
    env::var("USERNAME").unwrap_or_else(|_| "%USERNAME%".to_string())
}

fn cmd_accounts(args: AccountsArgs) -> Result<()> {
    use AccountsCmd::*;
    match args.command {
        List { vault, json } => {
            let dir = vault.dir();
            let key = vault.key(&dir)?;
            let accounts = list_accounts(&dir, key.as_ref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&accounts)?);
                return Ok(());
            }
            print_account_table(&dir, &accounts);
        }
        Export { config_dir, vault, label, key } => {
            let config_dir = config_dir.unwrap_or_else(|| default_config_dir("workbuddy"));
            let dir = vault.dir();
            let vkey = vault.key(&dir)?;
            let key = key.or_else(env_key);
            let meta = export_account(&config_dir, &dir, &label, key.as_deref(), vkey.as_ref())?;
            print_saved_meta(&meta, &dir);
        }
        Import { path, vault, label, key } => {
            let dir = vault.dir();
            let vkey = vault.key(&dir)?;
            let key = key.or_else(env_key);
            let meta = import_backup_account(&path, &dir, &label, key.as_deref(), vkey.as_ref())?;
            println!("[OK] Account imported:");
            print_saved_meta(&meta, &dir);
        }
        Remove { account, vault } => {
            let dir = vault.dir();
            let key = vault.key(&dir)?;
            let meta = remove_account(&dir, key.as_ref(), &account)?;
            println!("[OK] Removed account: {} ({})", meta.label, meta.id);
        }
        Rename { account, label, vault } => {
            let dir = vault.dir();
            let key = vault.key(&dir)?;
            let meta = rename_account(&dir, key.as_ref(), &account, &label)?;
            println!("[OK] Renamed account: {} ({})", meta.label, meta.id);
        }
        Clear { vault, yes } => {
            let dir = vault.dir();
            let key = vault.key(&dir)?;
            if !yes {
                bail!("clearing the account store is irreversible; pass --yes to confirm");
            }
            let n = clear_accounts(&dir, key.as_ref())?;
            println!("[OK] Cleared {n} account(s) from {}", dir.display());
        }
        InitVault { vault, password } => {
            let dir = vault.dir();
            let _key = init_vault(&dir, &password)?;
            println!("[OK] Account store encrypted with master password: {}", dir.display());
            if vault_dpapi_available(&dir) {
                println!("     DPAPI auto-unlock key saved for the current Windows user.");
            }
        }
        ChangePassword { vault, new_password } => {
            let dir = vault.dir();
            let old_key = vault
                .key(&dir)?
                .context("账号库尚未启用主密码保护")?;
            let _ = change_vault_password(&dir, &old_key, &new_password)?;
            println!("[OK] Master password changed.");
        }
        DisableVault { vault } => {
            let dir = vault.dir();
            let key = vault.key(&dir)?.context("账号库尚未启用主密码保护")?;
            disable_vault(&dir, &key)?;
            println!("[OK] Master password protection disabled; accounts stored as plain files.");
        }
        PackExport { vault, out, password } => {
            let dir = vault.dir();
            let key = vault.key(&dir)?;
            let n = export_pack(&dir, &out, &password, key.as_ref())?;
            println!("[OK] Exported {n} account(s) to encrypted pack: {}", out.display());
        }
        PackImport { vault, file, password } => {
            let dir = vault.dir();
            let key = vault.key(&dir)?;
            let n = import_pack(&file, &dir, &password, key.as_ref())?;
            println!("[OK] Imported {n} account(s) from pack into {}", dir.display());
        }
    }
    Ok(())
}

fn print_saved_meta(meta: &AccountMeta, dir: &Path) {
    println!("     id      : {}", meta.id);
    println!("     label   : {}", meta.label);
    println!("     nickname: {}", meta.nickname.as_deref().unwrap_or("-"));
    println!("     uid     : {}", meta.uid.as_deref().unwrap_or("-"));
    println!("     phone   : {}", meta.phone.as_deref().unwrap_or("-"));
    if let Some(v) = &meta.app_version {
        println!("     app ver : {v}");
    }
    println!("     store   : {}", dir.display());
}

fn print_account_table(dir: &Path, accounts: &[AccountMeta]) {
    if accounts.is_empty() {
        println!("No saved accounts in: {}", dir.display());
        return;
    }
    println!("Saved accounts in: {}", dir.display());
    if vault_enabled(dir) {
        println!("(encrypted account store)");
    }
    println!("{:<28} {:<14} {:<12} {:<18} {:<14} {}", "ID", "LABEL", "NICKNAME", "UID", "PHONE", "STATUS");
    for a in accounts {
        let now = now_ms();
        let status = match a.expires_at {
            Some(e) if u128::from(e) > now => "valid",
            Some(_) => "expired",
            None => "unknown",
        };
        println!(
            "{:<28} {:<14} {:<12} {:<18} {:<14} {}",
            a.id,
            a.label,
            a.nickname.as_deref().unwrap_or("-"),
            a.uid.as_deref().unwrap_or("-"),
            a.phone.as_deref().unwrap_or("-"),
            status,
        );
    }
}

fn env_non_empty(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn cmd_proxy(args: ProxyArgs) -> Result<()> {
    // Listing models only reads the local product config; no login or at-rest key is needed.
    if args.list_models {
        for m in load_product_models() {
            println!("{}\t{}", m.id, m.name);
        }
        return Ok(());
    }

    if args.account.is_some() && args.rotate {
        bail!("--account 与 --rotate 不能同时使用");
    }
    if args.config_dir.is_some() && (args.account.is_some() || args.rotate) {
        bail!("--config-dir 只能用于本机登录，不能与 --account 或 --rotate 同时使用");
    }

    let listen = args
        .listen
        .or_else(|| env_non_empty("WORKBUDDY_PROXY_LISTEN"))
        .or_else(|| args.port.map(|p| format!("{}:{p}", args.host)))
        .unwrap_or_else(|| DEFAULT_PROXY_LISTEN.to_string());
    let upstream = args
        .upstream
        .or_else(|| env_non_empty("WORKBUDDY_PROXY_UPSTREAM"))
        .unwrap_or_else(|| DEFAULT_PROXY_UPSTREAM.to_string());
    let at_rest_key = args
        .key
        .or_else(env_key)
        .context("缺少 at-rest 密钥：请通过 --key 或环境变量 WORKBUDDY_AT_REST_KEY 提供")?;
    let api_key = args
        .api_key
        .or_else(|| env_non_empty("WORKBUDDY_PROXY_API_KEY"))
        .filter(|k| !k.is_empty());

    let accounts_dir = args.accounts_dir.clone().unwrap_or_else(default_accounts_dir);
    let mut targets = Vec::new();
    let mut inline_credentials = Vec::new();
    let mut rotate = args.rotate;
    let mut account_labels: Vec<String> = Vec::new();
    let mut accounts_vault: Option<(PathBuf, Option<[u8; 32]>)> = None;

    if args.rotate || args.account.is_some() {
        let vkey = unlock_for_cli(&accounts_dir, args.vault_password.as_deref())?;
        if vault_enabled(&accounts_dir) {
            // Encrypted account store: decrypt selected tokens in memory.
            let metas = if args.rotate {
                list_accounts(&accounts_dir, vkey.as_ref())?
            } else if let Some(account) = &args.account {
                let meta = find_account(&accounts_dir, vkey.as_ref(), account)?
                    .with_context(|| {
                        format!(
                            "未找到已保存账号: {account}（账号库: {}）",
                            accounts_dir.display()
                        )
                    })?;
                vec![meta]
            } else {
                Vec::new()
            };
            if metas.is_empty() {
                bail!("账号库为空: {}", accounts_dir.display());
            }
            for meta in metas {
                let token = load_account_token(
                    &accounts_dir,
                    vkey.as_ref(),
                    &meta.id,
                    &at_rest_key,
                )
                .with_context(|| format!("加载账号「{}」的登录凭据失败", meta.label))?;
                account_labels.push(format!(
                    "{} ({})",
                    meta.label,
                    token.nickname.as_deref().unwrap_or(token.uid.as_str())
                ));
                if let Some(exp) = token.expires_at_ms {
                    if u64::try_from(now_ms()).unwrap_or(u64::MAX) >= exp {
                        eprintln!(
                            "[WARN] 账号「{}」登录令牌元数据已过期；若请求返回 401，请先重新登录。",
                            meta.label
                        );
                    }
                }
                inline_credentials.push(InlineCredential {
                    label: meta.label,
                    access_token: token.access_token,
                    uid: token.uid,
                    enterprise_id: None,
                    domain: token.domain.clone(),
                    expires_at: token.expires_at_ms,
                    refresh_token: token.refresh_token.clone(),
                    refresh_expires_at: token.refresh_expires_at_ms,
                    account_id: Some(meta.id.clone()),
                });
            }
            accounts_vault = Some((accounts_dir.clone(), vkey));
        } else {
            let source = if args.rotate {
                ProxyCredentialSource::AllAccounts {
                    accounts_dir: Some(accounts_dir.clone()),
                }
            } else {
                ProxyCredentialSource::Account {
                    accounts_dir: Some(accounts_dir.clone()),
                    account: args.account.clone().unwrap_or_default(),
                }
            };
            let resolved = resolve_proxy_targets(&source)?;
            account_labels = resolved.targets.iter().map(|t| t.label.clone()).collect();
            rotate = args.rotate || resolved.rotate;
            targets = resolved.targets;
        }
    } else {
        let source = ProxyCredentialSource::Local {
            config_dir: args.config_dir.clone(),
            kind: args.kind.clone(),
        };
        let resolved = resolve_proxy_targets(&source)?;
        targets = resolved.targets;
    }

    let extra_headers = args
        .headers
        .iter()
        .map(|raw| ProxyConfig::parse_extra_header(raw))
        .collect::<Result<Vec<_>>>()?;
    let max_body_bytes = (args.max_body_mb.max(1) as usize).saturating_mul(1024 * 1024);
    let mut config = ProxyConfig {
        listen: listen.clone(),
        upstream: upstream.clone(),
        key: at_rest_key,
        targets,
        inline_credentials,
        rotate,
        api_key: api_key.clone(),
        api_key_header: args.api_key_header,
        api_key_prefix: args.api_key_prefix,
        auth_header: args.auth_header,
        auth_prefix: args.auth_prefix,
        profile: ProxyProfile::parse(&args.profile)?,
        region: ProxyRegion::parse(&args.region)?,
        extra_headers,
        read_timeout_secs: args.timeout,
        connect_timeout_secs: args.connect_timeout,
        max_body_bytes,
        cors: !args.no_cors,
        verbose: args.verbose,
        accounts_dir: accounts_vault.as_ref().map(|(dir, _)| dir.clone()),
        vault_key: accounts_vault.as_ref().and_then(|(_, key)| *key),
        ..ProxyConfig::default()
    };
    if let Some(model) = args.default_model.clone() {
        if !config.models.iter().any(|m| m.id == model) {
            config.models.push(ModelInfo {
                id: model.clone(),
                name: model.clone(),
                max_input: None,
                max_output: None,
                vendor: None,
            });
        }
        config.default_model = model;
    }

    let listen_host = listen_host_part(&listen);
    if api_key.is_none() && !is_loopback_host(&listen_host) {
        eprintln!(
            "[WARN] 正在监听非本机地址 {listen} 且未设置 --api-key；任何能访问该端口的人都可以使用此账号。"
        );
    }

    let proxy = RunningProxy::start(config)?;
    for line in proxy.banner() {
        println!("{line}");
    }
    if !account_labels.is_empty() {
        println!("     凭据账号: {}", account_labels.join("、"));
    }
    println!("     客户端 Base URL: {}", proxy.base_url());
    println!("     反代同时提供 OpenAI/Anthropic 翻译接口和透传接口。");
    log_line(&format!(
        "proxy started: listen={} upstream={}",
        proxy.local_addr(),
        upstream
    ))?;

    proxy.wait();
    Ok(())
}

fn listen_host_part(listen: &str) -> String {
    if let Some(rest) = listen.strip_prefix('[') {
        if let Some((host, _)) = rest.split_once(']') {
            return host.to_string();
        }
    }
    match listen.rsplit_once(':') {
        Some((host, _)) if !host.contains(':') => host.to_string(),
        _ => listen.to_string(),
    }
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1")
}

fn cmd_gui() -> Result<()> {
    let exe = env::current_exe()?;
    let dir = exe.parent().context("cannot find exe directory")?;
    let candidates = ["workbuddy-gui.exe", "workbuddy-migrate-gui.exe"];
    for name in candidates {
        let path = dir.join(name);
        if path.is_file() {
            std::process::Command::new(&path)
                .spawn()
                .with_context(|| format!("failed to launch {}", path.display()))?;
            return Ok(());
        }
    }
    bail!("workbuddy-gui.exe not found next to {}", exe.display())
}

use std::process::Command;
