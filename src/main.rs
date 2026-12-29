// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

use std::env;
use std::fs;
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::Value;
use workbuddy_migrate::*;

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
    /// Manage saved accounts (multi-account store)
    Accounts(AccountsArgs),
    /// Launch the graphical interface (workbuddy-gui.exe)
    Gui,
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

#[derive(Parser, Debug)]
struct AccountsArgs {
    #[command(subcommand)]
    command: AccountsCmd,
}

#[derive(Subcommand, Debug)]
enum AccountsCmd {
    /// List saved accounts
    List {
        /// Accounts store directory
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Export current WorkBuddy login as a named account
    Export {
        /// Source WorkBuddy config directory
        #[arg(long)]
        config_dir: Option<PathBuf>,
        /// Accounts store directory
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Account label (also used as unique key; same label overwrites)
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
        /// Accounts store directory
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Rename a saved account label
    Rename {
        /// Account id or label
        account: String,
        /// New label
        label: String,
        /// Accounts store directory
        #[arg(long)]
        dir: Option<PathBuf>,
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
    let backup_path = if let Some(account) = &args.account {
        let dir = args.accounts_dir.clone().unwrap_or_else(default_accounts_dir);
        let meta = find_account(&dir, account)
            .with_context(|| format!("未找到已保存账号: {account}"))?;
        account_backup_dir(&dir, &meta.id)
    } else {
        args.backup.clone()
    };
    let target_dir = args
        .target_dir
        .unwrap_or_else(|| default_config_dir(&args.kind));
    let target_auth = install_credential(
        &backup_path,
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
    restore_credential(&target_dir, &args.kind, args.launch, |line| {
        println!("{line}")
    })?;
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
        println!("     Access expiry (metadata): {exp} ms ({status})");
    }
    if let Some(exp) = meta.refresh_expires_at_ms {
        let status = if u128::from(exp) > now { "not expired" } else { "EXPIRED" };
        println!("     Refresh expiry (metadata): {exp} ms ({status})");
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
        log_line(&format!("decrypted {} -> {}", auth_path.display(), out.display()))?;
        println!("[OK] Decrypted JSON written to: {}", out.display());
        println!("[WARN] The output contains plaintext login tokens. Keep it private.");
    } else {
        eprintln!("[WARN] Output contains plaintext login tokens. Keep it private.");
        println!("{text}");
    }
    Ok(())
}

fn cmd_accounts(args: AccountsArgs) -> Result<()> {
    match args.command {
        AccountsCmd::List { dir, json } => {
            let dir = dir.unwrap_or_else(default_accounts_dir);
            let accounts = list_accounts(&dir);
            if json {
                println!("{}", serde_json::to_string_pretty(&accounts)?);
                return Ok(());
            }
            if accounts.is_empty() {
                println!("No saved accounts in: {}", dir.display());
                return Ok(());
            }
            println!("Saved accounts in: {}", dir.display());
            println!("{:<28} {:<16} {:<14} {:<20} {}", "ID", "LABEL", "NICKNAME", "UID", "PHONE");
            for a in accounts {
                println!(
                    "{:<28} {:<16} {:<14} {:<20} {}",
                    a.id,
                    a.label,
                    a.nickname.as_deref().unwrap_or("-"),
                    a.uid.as_deref().unwrap_or("-"),
                    a.phone.as_deref().unwrap_or("-"),
                );
            }
        }
        AccountsCmd::Export { config_dir, dir, label, key } => {
            let config_dir = config_dir.unwrap_or_else(|| default_config_dir("workbuddy"));
            let dir = dir.unwrap_or_else(default_accounts_dir);
            let key = key.or_else(env_key);
            let meta = export_account(&config_dir, &dir, &label, key.as_deref())?;
            println!("[OK] Account saved:");
            println!("     id      : {}", meta.id);
            println!("     label   : {}", meta.label);
            println!("     nickname: {}", meta.nickname.as_deref().unwrap_or("-"));
            println!("     uid     : {}", meta.uid.as_deref().unwrap_or("-"));
            println!("     phone   : {}", meta.phone.as_deref().unwrap_or("-"));
            println!("     store   : {}", dir.display());
        }
        AccountsCmd::Remove { account, dir } => {
            let dir = dir.unwrap_or_else(default_accounts_dir);
            let meta = remove_account(&dir, &account)?;
            println!("[OK] Removed account: {} ({})", meta.label, meta.id);
        }
        AccountsCmd::Rename { account, label, dir } => {
            let dir = dir.unwrap_or_else(default_accounts_dir);
            let meta = rename_account(&dir, &account, &label)?;
            println!("[OK] Renamed account: {} -> {} ({})", meta.label, meta.id, meta.id);
        }
    }
    Ok(())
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
