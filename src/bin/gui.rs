#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// WorkBuddy 登录凭据迁移工具 - 原生 Rust 图形界面（单 exe，无需外部运行时）

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use workbuddy_migrate::*;

const APP_ID: &str = "WorkBuddy 登录凭据迁移工具";

fn env_default(name: &str, fallback: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1")
}

fn main() -> eframe::Result {
    if !acquire_single_instance() {
        message_box("WorkBuddy 登录凭据迁移工具已经在运行中。");
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_ID)
            .with_inner_size([1120.0, 820.0])
            .with_min_inner_size([940.0, 660.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_ID,
        options,
        Box::new(|cc| {
            setup_fonts(&cc.egui_ctx);
            Ok(Box::new(App::new(cc.egui_ctx.clone())))
        }),
    )
}

// ============================================================
// Windows integration: single instance, message box, hotkey
// ============================================================

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *mut c_void, initial: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, utype: u32) -> i32;
        fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, vk: u32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    static HOTKEY_FLAG: AtomicBool = AtomicBool::new(false);

    pub fn acquire_single_instance() -> bool {
        let name = wide("Local\\WorkBuddyMigrateGui-SingleInstance");
        unsafe {
            let handle = CreateMutexW(std::ptr::null_mut(), 1, name.as_ptr());
            if handle.is_null() {
                return true;
            }
            if GetLastError() == 183 {
                // ERROR_ALREADY_EXISTS
                CloseHandle(handle);
                return false;
            }
            true
        }
    }

    pub fn message_box(text: &str) {
        let text_w = wide(text);
        let cap_w = wide("WorkBuddy 登录凭据迁移工具");
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text_w.as_ptr(),
                cap_w.as_ptr(),
                0x40, // MB_ICONINFORMATION
            );
        }
    }

    pub fn start_hotkey_thread(ctx: eframe::egui::Context) {

        std::thread::spawn(move || unsafe {
            // Ctrl + Alt + W
            if RegisterHotKey(std::ptr::null_mut(), 1, 0x0002 | 0x0001, 0x57) == 0 {
                return;
            }
            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if msg.message == 0x0312 {
                    HOTKEY_FLAG.store(true, Ordering::SeqCst);
                    ctx.request_repaint();
                }
            }
        });
    }

    pub fn hotkey_pressed() -> bool {
        HOTKEY_FLAG.swap(false, Ordering::SeqCst)
    }
}

#[cfg(not(windows))]
mod win {
        pub fn acquire_single_instance() -> bool {
        true
    }
    pub fn message_box(_text: &str) {}
    pub fn start_hotkey_thread(_ctx: eframe::egui::Context) {}
    pub fn hotkey_pressed() -> bool {
        false
    }
}

fn acquire_single_instance() -> bool {
    win::acquire_single_instance()
}

fn message_box(text: &str) {
    win::message_box(text);
}

// ============================================================
// Fonts / formatting
// ============================================================

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
        "C:\\Windows\\Fonts\\Deng.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = fs::read(path) {
            let data = egui::FontData::from_owned(bytes);
            fonts.font_data.insert("cjk".to_owned(), Arc::new(data));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("cjk".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn format_ms(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60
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

fn remaining_text(exp: Option<u64>) -> String {
    match exp {
        None => "未知".to_string(),
        Some(e) => {
            let now = now_ms();
            if u128::from(e) > now {
                let secs = ((u128::from(e) - now) / 1000) as u64;
                let d = secs / 86_400;
                let h = (secs % 86_400) / 3600;
                let m = (secs % 3600) / 60;
                if d > 0 {
                    format!("剩余 {d}天 {h}小时")
                } else if h > 0 {
                    format!("剩余 {h}小时 {m}分")
                } else {
                    format!("剩余 {m}分")
                }
            } else {
                "已过期".to_string()
            }
        }
    }
}

fn expiry_text_short(exp: Option<u64>) -> String {
    match exp {
        None => "未知".to_string(),
        Some(e) if u128::from(e) > now_ms() => "有效".to_string(),
        Some(_) => "已过期".to_string(),
    }
}

fn target_dir_for(kind: &str) -> PathBuf {
    default_config_dir(kind)
}

fn current_uid(config_dir: &Path) -> Option<String> {
    let auth = config_dir.join(AUTH_REL);
    if !auth.is_file() {
        return None;
    }
    let value = read_json(&auth).ok()?;
    value
        .pointer("/account/uid")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

fn tray_icon_rgba() -> (Vec<u8>, u32, u32) {
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            // rounded blue square
            let dx = (x as f32 - 15.5).abs();
            let dy = (y as f32 - 15.5).abs();
            let rounded = dx < 14.0 && dy < 14.0 && !(dx > 12.0 && dy > 12.0);
            if rounded {
                let shade = 1.0 - (y as f32 / size as f32) * 0.25;
                rgba[idx] = (31.0 * shade) as u8;
                rgba[idx + 1] = (111.0 * shade) as u8;
                rgba[idx + 2] = (235.0 * shade) as u8;
                rgba[idx + 3] = 255;
            }
            // white "W"
            let in_w = (y >= 9 && y <= 23)
                && ((x >= 7 && x <= 10)
                    || (x >= 13 && x <= 15)
                    || (x >= 16 && x <= 18)
                    || (x >= 21 && x <= 24))
                && !(y >= 19 && x >= 11 && x <= 21);
            if in_w && rounded {
                rgba[idx] = 255;
                rgba[idx + 1] = 255;
                rgba[idx + 2] = 255;
            }
        }
    }
    (rgba, size, size)
}

// ============================================================
// App state
// ============================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    WorkBuddy,
    WorkBuddyAi,
    Custom,
}

impl TargetKind {
    fn as_str(self) -> &'static str {
        match self {
            TargetKind::WorkBuddy => "workbuddy",
            TargetKind::WorkBuddyAi => "workbuddy-ai",
            TargetKind::Custom => "custom",
        }
    }
}

struct App {
    accounts_dir: PathBuf,
    vault_key: Option<[u8; 32]>,
    locked: bool,
    lock_password: String,
    lock_error: String,
    accounts: Vec<AccountMeta>,
    selected: Option<String>,
    key_input: String,
    show_key: bool,
    export_source: String,
    export_label: String,
    export_dialog: bool,
    overwrite_confirm: Option<String>,
    delete_confirm: Option<(String, String)>,
    rename_state: Option<(String, String)>,
    clear_confirm: bool,
    init_vault_dialog: bool,
    new_pw: String,
    new_pw2: String,
    change_pw_dialog: bool,
    change_pw_old: String,
    change_pw_new: String,
    change_pw_new2: String,
    disable_vault_confirm: bool,
    import_backup_label: String,
    import_backup_path: Option<PathBuf>,
    import_backup_dialog: bool,
    pack_dialog: Option<(bool, String, String)>, // (is_export, path, password)
    rollback_dialog: bool,
    rollback_target: String,
    rollback_list: Vec<PathBuf>,
    rollback_selected: Option<usize>,
    logs: Vec<String>,
    status: (String, bool),
    current_workbuddy_uid: Option<String>,
    current_ai_uid: Option<String>,
    theme_pref: u8, // 0 system, 1 light, 2 dark
    english: bool,
    proxy: Option<RunningProxy>,
    proxy_host: String,
    proxy_port: String,
    proxy_upstream: String,
    proxy_api_key: String,
    proxy_default_model: String,
    proxy_profile: String,
    proxy_region: String,
    proxy_rotate: bool,
    proxy_extra_headers: String,
    proxy_auth_header: String,
    proxy_auth_prefix: String,
    proxy_timeout: String,
    proxy_connect_timeout: String,
    proxy_max_body_mb: String,
    proxy_cors: bool,
    proxy_verbose: bool,
    proxy_status_text: String,
    tray: Option<tray_icon::TrayIcon>,
    tray_sig: String,
    minimize_to_tray: bool,
    quitting: bool,
    visible: bool,
}

impl App {
    fn new(ctx: egui::Context) -> Self {
        let accounts_dir = default_accounts_dir();
        let vault = vault_enabled(&accounts_dir);
        let mut vault_key = None;
        let mut locked = false;
        if vault {
            match try_unlock_vault(&accounts_dir) {
                Some(k) => vault_key = Some(k),
                None => locked = true,
            }
        }
        let theme_pref = 0;
        let (proxy_host, proxy_port) = match std::env::var("WORKBUDDY_PROXY_LISTEN") {
            Ok(v) if !v.trim().is_empty() => match v.trim().rsplit_once(':') {
                Some((h, p)) if !h.is_empty() && !p.is_empty() => (h.to_string(), p.to_string()),
                _ => ("127.0.0.1".to_string(), DEFAULT_PORT.to_string()),
            },
            _ => ("127.0.0.1".to_string(), DEFAULT_PORT.to_string()),
        };
        let mut app = Self {
            accounts_dir,
            vault_key,
            locked,
            lock_password: String::new(),
            lock_error: String::new(),
            accounts: Vec::new(),
            selected: None,
            key_input: env_key().unwrap_or_default(),
            show_key: false,
            export_source: "workbuddy".to_string(),
            export_label: String::new(),
            export_dialog: false,
            overwrite_confirm: None,
            delete_confirm: None,
            rename_state: None,
            clear_confirm: false,
            init_vault_dialog: false,
            new_pw: String::new(),
            new_pw2: String::new(),
            change_pw_dialog: false,
            change_pw_old: String::new(),
            change_pw_new: String::new(),
            change_pw_new2: String::new(),
            disable_vault_confirm: false,
            import_backup_label: String::new(),
            import_backup_path: None,
            import_backup_dialog: false,
            pack_dialog: None,
            rollback_dialog: false,
            rollback_target: String::new(),
            rollback_list: Vec::new(),
            rollback_selected: None,
            logs: Vec::new(),
            status: ("就绪".to_string(), true),
            current_workbuddy_uid: None,
            current_ai_uid: None,
            theme_pref,
            english: false,
            proxy: None,
            proxy_host,
            proxy_port,
            proxy_upstream: env_default("WORKBUDDY_PROXY_UPSTREAM", DEFAULT_PROXY_UPSTREAM),
            proxy_api_key: std::env::var("WORKBUDDY_PROXY_API_KEY").unwrap_or_default(),
            proxy_default_model: DEFAULT_MODEL.to_string(),
            proxy_profile: "workbuddy".to_string(),
            proxy_region: "cn".to_string(),
            proxy_rotate: false,
            proxy_extra_headers: String::new(),
            proxy_auth_header: "Authorization".to_string(),
            proxy_auth_prefix: "Bearer ".to_string(),
            proxy_timeout: "900".to_string(),
            proxy_connect_timeout: "15".to_string(),
            proxy_max_body_mb: "64".to_string(),
            proxy_cors: true,
            proxy_verbose: false,
            proxy_status_text: String::new(),
            tray: None,
            tray_sig: String::new(),
            minimize_to_tray: true,
            quitting: false,
            visible: true,
        };
        app.log(format!("账号库目录: {}", app.accounts_dir.display()));
        app.log("提示：账号备份包含登录令牌，请勿分享账号库目录。");
        if vault_enabled(&app.accounts_dir) {
            if app.locked {
                app.log("账号库已启用主密码保护，等待解锁。");
            } else {
                app.log("已通过 Windows DPAPI 自动解锁账号库。");
            }
        }
        if !app.locked {
            app.refresh();
        }
        win::start_hotkey_thread(ctx);
        app
    }

    fn t(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { zh }
    }

    fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        for l in line.lines() {
            self.logs.push(l.to_string());
        }
        if self.logs.len() > 1000 {
            let drain = self.logs.len() - 1000;
            self.logs.drain(0..drain);
        }
    }

    fn set_status(&mut self, msg: impl Into<String>, ok: bool) {
        self.status = (msg.into(), ok);
    }

    fn refresh(&mut self) {
        if self.locked {
            return;
        }
        match list_accounts(&self.accounts_dir, self.vault_key.as_ref()) {
            Ok(list) => self.accounts = list,
            Err(err) => {
                self.log(format!("[错误] 读取账号库失败: {err:#}"));
                self.accounts.clear();
            }
        }
        if let Some(sel) = &self.selected {
            if !self.accounts.iter().any(|a| &a.id == sel) {
                self.selected = None;
            }
        }
        if self.selected.is_none() {
            self.selected = self.accounts.first().map(|a| a.id.clone());
        }
        self.current_workbuddy_uid = current_uid(&default_config_dir("workbuddy"));
        self.current_ai_uid = current_uid(&default_config_dir("workbuddy-ai"));
    }

    fn selected_account(&self) -> Option<AccountMeta> {
        let id = self.selected.as_ref()?;
        self.accounts.iter().find(|a| &a.id == id).cloned()
    }

    fn try_unlock(&mut self) {
        let pw = self.lock_password.trim().to_string();
        match unlock_vault_password(&self.accounts_dir, &pw) {
            Ok(key) => {
                self.vault_key = Some(key);
                self.locked = false;
                self.lock_password.clear();
                self.lock_error.clear();
                self.log("[成功] 账号库已解锁。");
                self.set_status("账号库已解锁", true);
                self.refresh();
            }
            Err(err) => {
                self.lock_error = format!("{err:#}");
                self.log(format!("[错误] 解锁失败: {}", self.lock_error));
            }
        }
    }

    fn do_export(&mut self) {
        let label = self.export_label.trim().to_string();
        if label.is_empty() {
            self.set_status("请先填写账号备注", false);
            return;
        }
        let source = if self.export_source == "workbuddy-ai" {
            "workbuddy-ai"
        } else {
            "workbuddy"
        };
        let config_dir = default_config_dir(source);
        let key = self.key_input.trim().to_string();
        let key_opt = if key.is_empty() { None } else { Some(key.as_str()) };
        match export_account(
            &config_dir,
            &self.accounts_dir,
            &label,
            key_opt,
            self.vault_key.as_ref(),
        ) {
            Ok(meta) => {
                self.log(format!(
                    "[成功] 已保存账号「{}」（昵称: {}，UID: {}，来源: {}）",
                    meta.label,
                    meta.nickname.as_deref().unwrap_or("-"),
                    meta.uid.as_deref().unwrap_or("-"),
                    source
                ));
                if let Some(ok) = meta.key_compatible {
                    if !ok {
                        self.log("[警告] 该凭据的 keyId 不在已知兼容列表，可能不被当前客户端接受。");
                    }
                }
                self.selected = Some(meta.id.clone());
                self.export_label.clear();
                self.export_dialog = false;
                self.set_status(format!("已导出账号「{}」", meta.label), true);
                self.refresh();
                self.rebuild_tray();
            }
            Err(err) => {
                self.log(format!("[错误] 导出失败: {err:#}"));
                self.set_status("导出失败，请查看日志", false);
            }
        }
    }

    fn install_selected(&mut self, kind: TargetKind) {
        let Some(acct) = self.selected_account() else {
            self.set_status("请先选择一个账号", false);
            return;
        };
        self.install_account(&acct.id, &acct.label, kind);
    }

    fn install_account(&mut self, id: &str, label: &str, kind: TargetKind) {
        let target_dir = match kind {
            TargetKind::Custom => {
                let Some(dir) = rfd::FileDialog::new()
                    .set_title("选择目标 WorkBuddy 配置目录（包含 auth 子目录）")
                    .pick_folder()
                else {
                    return;
                };
                dir
            }
            _ => target_dir_for(kind.as_str()),
        };
        let materialized = match materialize_account(&self.accounts_dir, self.vault_key.as_ref(), id) {
            Ok(m) => m,
            Err(err) => {
                self.log(format!("[错误] 读取账号失败: {err:#}"));
                self.set_status("读取账号失败", false);
                return;
            }
        };
        self.log(format!(
            "===== 正在导入账号「{}」到 {} =====",
            label,
            target_dir.display()
        ));
        let mut lines = Vec::new();
        let no_launch = kind == TargetKind::Custom;
        let result = install_credential(
            materialized.path(),
            &target_dir,
            kind.as_str(),
            no_launch,
            |l| lines.push(l.to_string()),
        );
        for l in lines {
            self.log(l);
        }
        match result {
            Ok(path) => {
                self.log(format!("[成功] 登录凭据已写入: {}", path.display()));
                self.set_status(format!("账号「{}」已导入", label), true);
            }
            Err(err) => {
                self.log(format!("[错误] 导入失败: {err:#}"));
                self.set_status("导入失败，请查看日志", false);
            }
        }
        self.refresh();
    }

    fn verify_selected(&mut self) {
        let Some(acct) = self.selected_account() else {
            self.set_status("请先选择一个账号", false);
            return;
        };
        self.log(format!("===== 校验账号「{}」 =====", acct.label));
        let materialized = match materialize_account(&self.accounts_dir, self.vault_key.as_ref(), &acct.id) {
            Ok(m) => m,
            Err(err) => {
                self.log(format!("[错误] {err:#}"));
                self.set_status("校验失败", false);
                return;
            }
        };
        let auth_path = materialized.path().join(AUTH_REL);
        let value = match read_json(&auth_path) {
            Ok(v) => v,
            Err(err) => {
                self.log(format!("[错误] {err:#}"));
                self.set_status("校验失败", false);
                return;
            }
        };
        let meta = match inspect_auth(&value) {
            Ok(m) => m,
            Err(err) => {
                self.log(format!("[错误] {err:#}"));
                self.set_status("校验失败", false);
                return;
            }
        };
        self.log(format!("[通过] 结构有效，加密字段 {} 个", meta.field_count));
        self.log(format!("        keyId: {}", meta.key_id.as_deref().unwrap_or("?")));
        if let Some(uid) = &meta.uid {
            self.log(format!("        UID: {uid}"));
        }
        if let Some(kid) = meta.key_id.as_deref() {
            if !is_known_key_id(kid) {
                self.log("        [警告] keyId 不在已知兼容列表。");
            }
        }
        if let Some(exp) = meta.expires_at_ms {
            self.log(format!(
                "        Access 元数据过期: {}（{}）",
                format_ms(exp),
                remaining_text(Some(exp))
            ));
        }
        if let Some(exp) = meta.refresh_expires_at_ms {
            self.log(format!(
                "        Refresh 元数据过期: {}（{}）",
                format_ms(exp),
                remaining_text(Some(exp))
            ));
        }
        let key = self.key_input.trim().to_string();
        if key.is_empty() {
            self.log("        未填写 at-rest 密钥，仅校验结构。填写密钥可解密验证令牌。");
            self.set_status(format!("账号「{}」结构校验通过", acct.label), true);
            return;
        }
        match parse_at_rest_key(&key) {
            Ok((k, kid)) => {
                if meta.key_id.as_deref() != Some(kid.as_str()) {
                    self.log(format!(
                        "[错误] 密钥不匹配：文件 keyId={}，密钥 keyId={kid}",
                        meta.key_id.as_deref().unwrap_or("?")
                    ));
                    self.set_status("密钥不匹配", false);
                    return;
                }
                let mut decrypted = value.clone();
                match decrypt_value(&mut decrypted, &k, &kid) {
                    Ok(()) => {
                        self.log("[通过] 解密成功");
                        if let Some(n) = decrypted.pointer("/account/nickname").and_then(|v| v.as_str()) {
                            self.log(format!("        昵称: {n}"));
                        }
                        if let Some(p) = decrypted.pointer("/account/phoneNumber").and_then(|v| v.as_str()) {
                            self.log(format!("        手机: {p}"));
                        }
                        for field in ["accessToken", "refreshToken"] {
                            if let Some(tok) = decrypted
                                .pointer(&format!("/auth/{field}"))
                                .and_then(|v| v.as_str())
                            {
                                match jwt_summary(tok) {
                                    Some((_, status)) => self.log(format!("        {field}: {status}")),
                                    None => self.log(format!("        {field}: 不是 JWT")),
                                }
                            }
                        }
                        self.set_status(format!("账号「{}」校验并解密通过", acct.label), true);
                    }
                    Err(err) => {
                        self.log(format!("[错误] 解密失败: {err:#}"));
                        self.set_status("解密失败", false);
                    }
                }
            }
            Err(err) => {
                self.log(format!("[错误] 密钥格式无效: {err:#}"));
                self.set_status("密钥格式无效", false);
            }
        }
    }

    fn decrypt_selected(&mut self) {
        let Some(acct) = self.selected_account() else {
            self.set_status("请先选择一个账号", false);
            return;
        };
        let key = self.key_input.trim().to_string();
        if key.is_empty() {
            self.set_status("请先在 at-rest 密钥输入框中填写密钥", false);
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_title("保存解密后的 JSON（包含明文令牌，请注意保管）")
            .set_file_name("workbuddy-decrypted.json")
            .add_filter("JSON 文件", &["json"])
            .save_file()
        else {
            return;
        };
        let materialized = match materialize_account(&self.accounts_dir, self.vault_key.as_ref(), &acct.id) {
            Ok(m) => m,
            Err(err) => {
                self.log(format!("[错误] {err:#}"));
                self.set_status("解密失败", false);
                return;
            }
        };
        let auth_path = materialized.path().join(AUTH_REL);
        match decrypt_auth_file(&auth_path, &key) {
            Ok(value) => match serde_json::to_string_pretty(&value)
                .map_err(anyhow::Error::from)
                .and_then(|text| fs::write(&path, text).map_err(anyhow::Error::from))
            {
                Ok(()) => {
                    self.log(format!("[成功] 解密结果已写入: {}", path.display()));
                    self.log("[警告] 该文件包含明文登录令牌，使用后请及时删除；推荐使用“解密并立即清理”。");
                    self.set_status("解密完成", true);
                }
                Err(err) => {
                    self.log(format!("[错误] 写入失败: {err:#}"));
                    self.set_status("写入失败", false);
                }
            },
            Err(err) => {
                self.log(format!("[错误] 解密失败: {err:#}"));
                self.set_status("解密失败", false);
            }
        }
    }

    /// Decrypt to a temp file, open it with the default editor, and delete it when the editor closes.
    fn decrypt_and_cleanup(&mut self) {
        let Some(acct) = self.selected_account() else {
            self.set_status("请先选择一个账号", false);
            return;
        };
        let key = self.key_input.trim().to_string();
        if key.is_empty() {
            self.set_status("请先在 at-rest 密钥输入框中填写密钥", false);
            return;
        }
        let materialized = match materialize_account(&self.accounts_dir, self.vault_key.as_ref(), &acct.id) {
            Ok(m) => m,
            Err(err) => {
                self.log(format!("[错误] {err:#}"));
                self.set_status("解密失败", false);
                return;
            }
        };
        let auth_path = materialized.path().join(AUTH_REL);
        match decrypt_auth_file(&auth_path, &key) {
            Ok(value) => match serde_json::to_string_pretty(&value) {
                Ok(text) => {
                    let tmp = std::env::temp_dir().join(format!(
                        "workbuddy-decrypted-{}.json",
                        std::process::id()
                    ));
                    if let Err(err) = fs::write(&tmp, text) {
                        self.log(format!("[错误] 写入临时文件失败: {err}"));
                        self.set_status("解密失败", false);
                        return;
                    }
                    self.log(format!("[成功] 已写入临时明文文件: {}", tmp.display()));
                    self.log("[提示] 文件将在关闭编辑器后自动安全删除。");
                    let tmp_for_thread = tmp.clone();
                    std::thread::spawn(move || {
                        let mut child = if cfg!(windows) {
                            Command::new("notepad").arg(&tmp_for_thread).spawn()
                        } else {
                            Command::new("xdg-open").arg(&tmp_for_thread).spawn()
                        };
                        if let Ok(c) = child.as_mut() {
                            let _ = c.wait();
                        }
                        let _ = fs::write(&tmp_for_thread, vec![b' '; 4096]);
                        let _ = fs::remove_file(&tmp_for_thread);
                    });
                    self.set_status("已打开临时明文文件", true);
                }
                Err(err) => {
                    self.log(format!("[错误] 序列化失败: {err}"));
                    self.set_status("解密失败", false);
                }
            },
            Err(err) => {
                self.log(format!("[错误] 解密失败: {err:#}"));
                self.set_status("解密失败", false);
            }
        }
    }

    fn import_backup_begin(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("选择旧版备份目录（包含 auth 子目录）或 workbuddy-desktop.info 文件")
            .pick_folder()
        else {
            return;
        };
        self.import_backup_path = Some(path);
        if self.import_backup_label.trim().is_empty() {
            self.import_backup_label = format!("导入账号{}", self.accounts.len() + 1);
        }
        self.import_backup_dialog = true;
    }

    fn do_import_backup(&mut self) {
        let Some(path) = self.import_backup_path.clone() else {
            return;
        };
        let label = self.import_backup_label.trim().to_string();
        if label.is_empty() {
            self.set_status("请填写账号备注", false);
            return;
        }
        let key = self.key_input.trim().to_string();
        let key_opt = if key.is_empty() { None } else { Some(key.as_str()) };
        match import_backup_account(&path, &self.accounts_dir, &label, key_opt, self.vault_key.as_ref()) {
            Ok(meta) => {
                self.log(format!(
                    "[成功] 已从备份导入账号「{}」（昵称: {}，UID: {}）",
                    meta.label,
                    meta.nickname.as_deref().unwrap_or("-"),
                    meta.uid.as_deref().unwrap_or("-")
                ));
                self.selected = Some(meta.id.clone());
                self.import_backup_dialog = false;
                self.import_backup_path = None;
                self.import_backup_label.clear();
                self.set_status("旧备份导入完成", true);
                self.refresh();
                self.rebuild_tray();
            }
            Err(err) => {
                self.log(format!("[错误] 导入旧备份失败: {err:#}"));
                self.set_status("导入旧备份失败", false);
            }
        }
    }

    fn open_rollback(&mut self, kind: &str) {
        let dir = target_dir_for(kind);
        self.rollback_target = kind.to_string();
        self.rollback_list = list_backups(&dir);
        self.rollback_selected = if self.rollback_list.is_empty() { None } else { Some(0) };
        self.rollback_dialog = true;
        if self.rollback_list.is_empty() {
            self.log(format!("[提示] {} 没有可用的备份", dir.display()));
        }
    }

    fn do_rollback(&mut self) {
        let Some(idx) = self.rollback_selected else {
            return;
        };
        let Some(file) = self.rollback_list.get(idx).cloned() else {
            return;
        };
        let kind = self.rollback_target.clone();
        let dir = target_dir_for(&kind);
        let mut lines = Vec::new();
        let result = restore_credential_from(&dir, &kind, Some(&file), false, |l| lines.push(l.to_string()));
        for l in lines {
            self.log(l);
        }
        match result {
            Ok(path) => {
                self.log(format!("[成功] 已恢复历史备份: {}", file.display()));
                let _ = path;
                self.set_status("恢复历史备份成功", true);
                self.rollback_dialog = false;
                self.refresh();
            }
            Err(err) => {
                self.log(format!("[错误] 恢复失败: {err:#}"));
                self.set_status("恢复失败", false);
            }
        }
    }

    fn start_proxy(&mut self) {
        let key = self.key_input.trim().to_string();
        if key.is_empty() {
            self.set_status("启动反代前请先填写 at-rest 密钥", false);
            self.log("[错误] 启动反代需要 at-rest 密钥（用于解密登录令牌）。");
            return;
        }
        let host = self.proxy_host.trim().to_string();
        if host.is_empty() {
            self.set_status("监听地址不能为空", false);
            self.log("[错误] 请填写监听主机（默认 127.0.0.1）。");
            return;
        }
        let port: u16 = self.proxy_port.trim().parse().unwrap_or(DEFAULT_PORT);
        let listen = format!("{host}:{port}");
        let upstream = self.proxy_upstream.trim().to_string();
        let upstream = if upstream.is_empty() {
            DEFAULT_PROXY_UPSTREAM.to_string()
        } else {
            upstream
        };

        let extra_headers = match self
            .proxy_extra_headers
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(ProxyConfig::parse_extra_header)
            .collect::<std::result::Result<Vec<_>, _>>()
        {
            Ok(v) => v,
            Err(err) => {
                self.log(format!("[错误] 额外的上游请求头格式无效: {err:#}"));
                self.set_status("额外请求头格式无效（应为 Name: Value，每行一个）", false);
                return;
            }
        };
        let profile = match ProxyProfile::parse(&self.proxy_profile) {
            Ok(p) => p,
            Err(err) => {
                self.log(format!("[错误] {err:#}"));
                self.set_status("配置档无效", false);
                return;
            }
        };
        let region = match ProxyRegion::parse(&self.proxy_region) {
            Ok(r) => r,
            Err(err) => {
                self.log(format!("[错误] {err:#}"));
                self.set_status("区域无效", false);
                return;
            }
        };
        let parse_num = |s: &str, fallback: u64| -> u64 {
            s.trim()
                .parse::<u64>()
                .ok()
                .filter(|v| *v > 0)
                .unwrap_or(fallback)
        };
        let read_timeout_secs = parse_num(&self.proxy_timeout, 900);
        let connect_timeout_secs = parse_num(&self.proxy_connect_timeout, 15);
        let max_body_mb = parse_num(&self.proxy_max_body_mb, 64).clamp(1, 4096);
        let max_body_bytes = (max_body_mb as usize).saturating_mul(1024 * 1024);
        if self.proxy_api_key.trim().is_empty() && !is_loopback_host(&host) {
            self.log(format!(
                "[警告] 正在监听非本机地址 {listen} 且未设置本地 API Key；同网段的其他人都可以使用此账号。"
            ));
        }

        // Credential source: rotate all accounts, selected account, or local login file.
        let mut targets = Vec::new();
        let mut inline_credentials = Vec::new();
        let mut rotate = false;
        let mut account_tokens: Vec<(String, Option<u64>)> = Vec::new();
        if self.proxy_rotate {
            if self.accounts.is_empty() {
                self.log("[错误] 已勾选轮询全部账号，但账号库中没有已保存账号。");
                self.set_status("没有可轮询的账号", false);
                return;
            }
            for acct in self.accounts.clone() {
                match load_account_token(&self.accounts_dir, self.vault_key.as_ref(), &acct.id, &key) {
                    Ok(token) => {
                        account_tokens.push((acct.label.clone(), token.expires_at_ms));
                        inline_credentials.push(InlineCredential {
                            label: acct.label.clone(),
                            access_token: token.access_token,
                            uid: token.uid,
                            enterprise_id: None,
                            domain: token.domain.clone(),
                            expires_at: token.expires_at_ms,
                            refresh_token: token.refresh_token.clone(),
                            refresh_expires_at: token.refresh_expires_at_ms,
                            account_id: Some(acct.id.clone()),
                        });
                    }
                    Err(err) => {
                        self.log(format!("[错误] 读取账号「{}」的登录令牌失败: {err:#}", acct.label));
                        self.set_status("读取登录令牌失败", false);
                        return;
                    }
                }
            }
            rotate = inline_credentials.len() > 1;
        } else if let Some(acct) = self.selected_account() {
            match load_account_token(&self.accounts_dir, self.vault_key.as_ref(), &acct.id, &key) {
                Ok(token) => {
                    account_tokens.push((acct.label.clone(), token.expires_at_ms));
                    inline_credentials.push(InlineCredential {
                        label: acct.label.clone(),
                        access_token: token.access_token,
                        uid: token.uid,
                        enterprise_id: None,
                        domain: token.domain.clone(),
                        expires_at: token.expires_at_ms,
                        refresh_token: token.refresh_token.clone(),
                        refresh_expires_at: token.refresh_expires_at_ms,
                        account_id: Some(acct.id.clone()),
                    });
                }
                Err(err) => {
                    self.log(format!("[错误] 读取登录令牌失败: {err:#}"));
                    self.set_status("读取登录令牌失败", false);
                    return;
                }
            }
        } else {
            let source = if self.export_source == "workbuddy-ai" {
                "workbuddy-ai"
            } else {
                "workbuddy"
            };
            let source_kind = ProxyCredentialSource::Local {
                config_dir: Some(default_config_dir(source)),
                kind: source.to_string(),
            };
            match resolve_proxy_targets(&source_kind) {
                Ok(resolved) => targets = resolved.targets,
                Err(err) => {
                    self.log(format!("[错误] 读取本机登录凭据失败: {err:#}"));
                    self.set_status("读取本机登录凭据失败", false);
                    return;
                }
            }
        }
        for (label, exp) in &account_tokens {
            if let Some(exp) = exp {
                if u128::from(*exp) <= now_ms() {
                    self.log(format!(
                        "[警告] 账号「{label}」的登录令牌元数据已过期；若请求返回 401，请先重新登录。"
                    ));
                }
            }
        }

        let api_key = self.proxy_api_key.trim().to_string();
        let model = self.proxy_default_model.trim().to_string();
        let model = if model.is_empty() {
            DEFAULT_MODEL.to_string()
        } else {
            model
        };
        let mut cfg = ProxyConfig {
            listen,
            upstream,
            key,
            targets,
            inline_credentials,
            rotate,
            api_key: if api_key.is_empty() { None } else { Some(api_key) },
            api_key_header: "Authorization".to_string(),
            api_key_prefix: "Bearer ".to_string(),
            auth_header: self.proxy_auth_header.trim().to_string(),
            auth_prefix: self.proxy_auth_prefix.clone(),
            profile,
            region,
            extra_headers,
            read_timeout_secs,
            connect_timeout_secs,
            max_body_bytes,
            cors: self.proxy_cors,
            verbose: self.proxy_verbose,
            default_model: model.clone(),
            accounts_dir: Some(self.accounts_dir.clone()),
            vault_key: self.vault_key,
            ..ProxyConfig::default()
        };
        if !cfg.models.iter().any(|m| m.id == model) {
            cfg.models.push(ModelInfo {
                id: model.clone(),
                name: model.clone(),
                max_input: None,
                max_output: None,
                vendor: None,
            });
        }
        match RunningProxy::start(cfg) {
            Ok(server) => {
                for line in server.banner() {
                    self.log(line);
                }
                self.log(format!("        客户端 Base URL : {}", server.base_url()));
                self.log(format!("        OpenAI Base URL : {}", server.endpoint()));
                self.log(format!(
                    "        Anthropic Base  : {} (POST /messages)",
                    server.base_url()
                ));
                self.log(format!(
                    "        状态接口        : {}{}/status",
                    server.base_url(),
                    PROXY_CONTROL_PREFIX
                ));
                if !account_tokens.is_empty() && account_tokens.len() <= 3 {
                    self.log(format!(
                        "        账号            : {}",
                        account_tokens
                            .iter()
                            .map(|(l, _)| l.as_str())
                            .collect::<Vec<_>>()
                            .join("、")
                    ));
                }
                if let Some(acct) = self.selected_account() {
                    if !rotate && account_tokens.is_empty() {
                        self.log(format!("        账号            : {}", acct.label));
                    }
                }
                self.log("        在其他 AI 软件中填写 Base URL；API Key 填本地反代密钥（若已设置）。");
                self.log("        OpenAI: /v1/chat/completions、/v1/models；Anthropic: /v1/messages；其他路径透传。");
                self.proxy_status_text = format!("运行中：{}", server.base_url());
                self.proxy = Some(server);
                self.set_status("本地反代已启动", true);
            }
            Err(err) => {
                self.log(format!("[错误] 启动反代失败: {err:#}"));
                self.set_status("启动反代失败", false);
            }
        }
    }

    fn stop_proxy(&mut self) {
        if let Some(server) = self.proxy.take() {
            let base = server.base_url();
            server.stop();
            drop(server);
            self.proxy_status_text.clear();
            self.log(format!("[完成] 本地反代已停止: {base}"));
            self.set_status("本地反代已停止", true);
        }
    }

    fn refresh_proxy_status(&mut self) {
        let Some(server) = &self.proxy else {
            self.log("[提示] 本地反代尚未启动。");
            return;
        };
        let base = server.base_url();
        let api_key = self.proxy_api_key.trim().to_string();
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(5))
            .build();
        let mut req = agent.get(&format!("{base}{PROXY_CONTROL_PREFIX}/status"));
        if !api_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {api_key}"));
        }
        match req.call() {
            Ok(resp) => {
                let text = resp.into_string().unwrap_or_default();
                let summary = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .map(|v| {
                        let accounts = v
                            .get("accounts")
                            .and_then(|a| a.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0);
                        let forwarded = v
                            .pointer("/requests/forwarded")
                            .and_then(|n| n.as_u64())
                            .unwrap_or(0);
                        let total = v
                            .pointer("/requests/total")
                            .and_then(|n| n.as_u64())
                            .unwrap_or(0);
                        let retries = v
                            .pointer("/requests/retries")
                            .and_then(|n| n.as_u64())
                            .unwrap_or(0);
                        format!(
                            "运行中：{base}｜账号 {accounts} 个｜请求 {forwarded}/{total}｜重试 {retries}"
                        )
                    })
                    .unwrap_or_else(|| format!("运行中：{base}"));
                self.proxy_status_text = summary.clone();
                self.log(format!("[状态] {summary}"));
            }
            Err(err) => {
                self.proxy_status_text = format!("状态获取失败：{err}");
                self.log(format!("[错误] 获取反代状态失败: {err}"));
            }
        }
    }

    fn rebuild_tray(&mut self) {
        let sig = self
            .accounts
            .iter()
            .map(|a| format!("{}:{}", a.id, a.label))
            .collect::<Vec<_>>()
            .join("|");
        if sig == self.tray_sig && self.tray.is_some() {
            return;
        }
        self.tray = None;
        match build_tray(&self.accounts) {
            Ok(icon) => {
                self.tray = Some(icon);
                self.tray_sig = sig;
            }
            Err(_) => {}
        }
    }
}

fn build_tray(accounts: &[AccountMeta]) -> Result<tray_icon::TrayIcon, String> {
    use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIconBuilder};
    let (rgba, w, h) = tray_icon_rgba();
    let icon = Icon::from_rgba(rgba, w, h).map_err(|e| e.to_string())?;
    let menu = Menu::new();
    let show = MenuItem::with_id("show", "显示主窗口", true, None);
    let quit = MenuItem::with_id("quit", "退出", true, None);
    let _ = menu.append(&show);
    let _ = menu.append(&PredefinedMenuItem::separator());
    for a in accounts.iter().take(20) {
        let item = MenuItem::with_id(
            format!("acct:{}", a.id),
            format!("切换到：{}", a.label),
            true,
            None,
        );
        let _ = menu.append(&item);
    }
    if !accounts.is_empty() {
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    let _ = menu.append(&quit);
    TrayIconBuilder::new()
        .with_id("workbuddy-tray")
        .with_icon(icon)
        .with_tooltip(APP_ID)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| e.to_string())
}

// ============================================================
// UI
// ============================================================

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.locked {
                self.locked_ui(ui);
                return;
            }
            self.main_ui(ui);
        });
        self.dialogs(ctx);
        self.handle_system_events(ctx);
        ctx.request_repaint_after(Duration::from_secs(15));
    }
}

impl App {
    fn locked_ui(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(120.0);
            ui.heading("账号库已加密，请输入主密码解锁");
            ui.add_space(12.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.lock_password)
                    .password(true)
                    .desired_width(360.0)
                    .hint_text("主密码"),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(8.0);
            if ui.button("解锁").clicked() || enter {
                self.try_unlock();
            }
            if !self.lock_error.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(180, 60, 50), &self.lock_error);
            }
            ui.add_space(16.0);
            ui.weak(format!("账号库目录: {}", self.accounts_dir.display()));
        });
    }

    fn main_ui(&mut self, ui: &mut egui::Ui) {
        let mut theme_change = None;
        ui.horizontal(|ui| {
            ui.heading(self.t("WorkBuddy 登录凭据迁移工具", "WorkBuddy Login Migration"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(if self.english { "中文" } else { "English" })
                    .clicked()
                {
                    self.english = !self.english;
                }
                egui::ComboBox::from_id_salt("theme")
                    .selected_text(match self.theme_pref {
                        1 => self.t("浅色", "Light"),
                        2 => self.t("深色", "Dark"),
                        _ => self.t("跟随系统", "System"),
                    })
                    .show_ui(ui, |ui| {
                        if ui.selectable_value(&mut theme_change, Some(0u8), self.t("跟随系统", "System")).clicked() {}
                        if ui.selectable_value(&mut theme_change, Some(1u8), self.t("浅色", "Light")).clicked() {}
                        if ui.selectable_value(&mut theme_change, Some(2u8), self.t("深色", "Dark")).clicked() {}
                    });
                if ui.button(self.t("恢复历史备份", "Rollback")).clicked() {
                    self.open_rollback("workbuddy");
                }
            });
        });
        if let Some(pref) = theme_change {
            self.theme_pref = pref;
        }
        match self.theme_pref {
            1 => ui.ctx().set_theme(egui::ThemePreference::Light),
            2 => ui.ctx().set_theme(egui::ThemePreference::Dark),
            _ => ui.ctx().set_theme(egui::ThemePreference::System),
        }

        ui.horizontal(|ui| {
            ui.label(self.t("当前 WorkBuddy:", "Current WorkBuddy:"));
            if let Some(uid) = &self.current_workbuddy_uid {
                ui.colored_label(
                    egui::Color32::from_rgb(20, 130, 60),
                    format!("{}（UID {uid}）", self.t("已登录", "Signed in")),
                );
            } else {
                ui.colored_label(
                    egui::Color32::from_rgb(180, 60, 50),
                    self.t("未登录", "Not signed in"),
                );
            }
            ui.separator();
            ui.label("WorkBuddy AI:");
            if let Some(uid) = &self.current_ai_uid {
                ui.colored_label(
                    egui::Color32::from_rgb(20, 130, 60),
                    format!("{}（UID {uid}）", self.t("已登录", "Signed in")),
                );
            } else {
                ui.weak(self.t("未登录", "Not signed in"));
            }
            ui.separator();
            ui.label(format!(
                "{}: {}",
                self.t("账号库", "Vault"),
                if vault_enabled(&self.accounts_dir) {
                    if vault_dpapi_available(&self.accounts_dir) {
                        "已加密（DPAPI 自动解锁）"
                    } else {
                        "已加密"
                    }
                } else {
                    "未加密（仅本机文件保护）"
                }
            ));
        });

        // token expiry reminder banner
        let soon: Vec<&AccountMeta> = self
            .accounts
            .iter()
            .filter(|a| {
                a.expires_at
                    .map(|e| u128::from(e) > now_ms() && u128::from(e) - now_ms() < 3_600_000)
                    .unwrap_or(false)
                    || a.expires_at.map(|e| u128::from(e) <= now_ms()).unwrap_or(false)
            })
            .collect();
        if !soon.is_empty() {
            ui.colored_label(
                egui::Color32::from_rgb(200, 120, 20),
                format!(
                    "提醒：{} 个账号的 Access 令牌已过期或将在 1 小时内过期，请重新登录并导出更新。",
                    soon.len()
                ),
            );
        }

        ui.horizontal(|ui| {
            ui.label(self.t("at-rest 密钥（可选）:", "At-rest key (optional):"));
            ui.add(
                egui::TextEdit::singleline(&mut self.key_input)
                    .password(!self.show_key)
                    .desired_width(470.0)
                    .hint_text("Base64 密钥，用于解析昵称/手机和校验解密"),
            );
            let show_lbl = self.t("显示", "Show");
            ui.checkbox(&mut self.show_key, show_lbl);
        });

        ui.separator();

        ui.horizontal_wrapped(|ui| {
            ui.label(self.t("来源:", "Source:"));
            egui::ComboBox::from_id_salt("export_source")
                .selected_text(match self.export_source.as_str() {
                    "workbuddy-ai" => "WorkBuddy AI (.workbuddy-ai)",
                    _ => "WorkBuddy (.workbuddy)",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.export_source,
                        "workbuddy".to_string(),
                        "WorkBuddy (.workbuddy)",
                    );
                    ui.selectable_value(
                        &mut self.export_source,
                        "workbuddy-ai".to_string(),
                        "WorkBuddy AI (.workbuddy-ai)",
                    );
                });
            if ui.button(self.t("导出当前登录为新账号...", "Export current login...")).clicked() {
                if self.export_label.trim().is_empty() {
                    self.export_label = format!("账号{}", self.accounts.len() + 1);
                }
                self.export_dialog = true;
            }
            if ui.button(self.t("导入旧备份...", "Import old backup...")).clicked() {
                self.import_backup_begin();
            }
            if ui.button(self.t("刷新", "Refresh")).clicked() {
                self.refresh();
                self.set_status("已刷新账号列表", true);
            }
            if ui.button(self.t("打开账号库目录", "Open vault folder")).clicked() {
                let _ = fs::create_dir_all(&self.accounts_dir);
                let _ = Command::new("explorer").arg(&self.accounts_dir).spawn();
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label(self.t("账号库安全:", "Vault security:"));
            if vault_enabled(&self.accounts_dir) {
                if ui.button(self.t("修改主密码...", "Change password...")).clicked() {
                    self.change_pw_old.clear();
                    self.change_pw_new.clear();
                    self.change_pw_new2.clear();
                    self.change_pw_dialog = true;
                }
                if ui.button(self.t("移除主密码保护", "Disable protection")).clicked() {
                    self.disable_vault_confirm = true;
                }
            } else if ui.button(self.t("启用主密码保护...", "Enable master password...")).clicked() {
                self.new_pw.clear();
                self.new_pw2.clear();
                self.init_vault_dialog = true;
            }
            if ui.button(self.t("导出加密账号库...", "Export encrypted pack...")).clicked() {
                self.pack_dialog = Some((true, String::new(), String::new()));
            }
            if ui.button(self.t("导入加密账号库...", "Import encrypted pack...")).clicked() {
                self.pack_dialog = Some((false, String::new(), String::new()));
            }
            if ui.button(self.t("清空账号库...", "Clear vault...")).clicked() {
                self.clear_confirm = true;
            }
        });

        ui.separator();
        let endpoint = self.proxy.as_ref().map(|p| p.endpoint());
        let base_url = self.proxy.as_ref().map(|p| p.base_url());
        egui::CollapsingHeader::new(format!(
            "{} {}",
            self.t("本地反代（OpenAI / Anthropic 兼容 + 透传）", "Local proxy (OpenAI / Anthropic + pass-through)"),
            if endpoint.is_some() { self.t("● 运行中", "● running") } else { "" }
        ))
        .id_salt("proxy_section")
        .default_open(endpoint.is_some())
        .show(ui, |ui| {
            let running = self.proxy.is_some();
            let api_key_hint = self.t("留空则不校验", "empty = no auth");
            let rotate_label = self.t("轮询全部已保存账号", "Rotate all saved accounts");
            let verbose_label = self.t("请求日志", "Verbose log");
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(self.t("监听主机:", "Listen host:"));
                    ui.add(egui::TextEdit::singleline(&mut self.proxy_host).desired_width(110.0));
                    ui.label(self.t("端口:", "Port:"));
                    ui.add(egui::TextEdit::singleline(&mut self.proxy_port).desired_width(60.0));
                    ui.label(self.t("上游地址:", "Upstream:"));
                    ui.add(egui::TextEdit::singleline(&mut self.proxy_upstream).desired_width(220.0));
                    ui.label(self.t("默认模型:", "Default model:"));
                    ui.add(egui::TextEdit::singleline(&mut self.proxy_default_model).desired_width(160.0));
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(self.t("本地 API Key（可选）:", "Local API key (optional):"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.proxy_api_key)
                            .desired_width(150.0)
                            .hint_text(api_key_hint),
                    );
                    ui.separator();
                    ui.label(self.t("请求头配置档:", "Header profile:"));
                    ui.selectable_value(&mut self.proxy_profile, "workbuddy".to_string(), "WorkBuddy");
                    ui.selectable_value(&mut self.proxy_profile, "generic".to_string(), "Generic");
                    ui.separator();
                    ui.label(self.t("区域:", "Region:"));
                    ui.selectable_value(&mut self.proxy_region, "cn".to_string(), "CN");
                    ui.selectable_value(&mut self.proxy_region, "global".to_string(), "Global");
                });
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.proxy_rotate, rotate_label);
                    ui.checkbox(&mut self.proxy_cors, "CORS");
                    ui.checkbox(&mut self.proxy_verbose, verbose_label);
                    if self.proxy_rotate && self.accounts.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(200, 120, 40),
                            self.t("账号库为空", "account store empty"),
                        );
                    }
                });
                egui::CollapsingHeader::new(self.t(
                    "高级选项（鉴权头 / 额外请求头 / 超时 / 请求体上限）",
                    "Advanced (auth header / extra headers / timeouts / body limit)",
                ))
                .id_salt("proxy_advanced")
                .default_open(false)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(self.t("上游鉴权头:", "Upstream auth header:"));
                        ui.add(egui::TextEdit::singleline(&mut self.proxy_auth_header).desired_width(130.0));
                        ui.label(self.t("前缀:", "Prefix:"));
                        ui.add(egui::TextEdit::singleline(&mut self.proxy_auth_prefix).desired_width(90.0));
                        ui.label(self.t("响应空闲超时(秒):", "Read timeout (s):"));
                        ui.add(egui::TextEdit::singleline(&mut self.proxy_timeout).desired_width(60.0));
                        ui.label(self.t("连接超时(秒):", "Connect timeout (s):"));
                        ui.add(egui::TextEdit::singleline(&mut self.proxy_connect_timeout).desired_width(50.0));
                        ui.label(self.t("请求体上限(MiB):", "Max body (MiB):"));
                        ui.add(egui::TextEdit::singleline(&mut self.proxy_max_body_mb).desired_width(50.0));
                    });
                    ui.label(self.t(
                        "额外上游请求头（每行一个 Name: Value，可覆盖默认请求头）:",
                        "Extra upstream headers (one Name: Value per line, overrides defaults):",
                    ));
                    ui.add(
                        egui::TextEdit::multiline(&mut self.proxy_extra_headers)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .hint_text("X-Custom: value"),
                    );
                });
            });
            ui.horizontal_wrapped(|ui| {
                let running = self.proxy.is_some();
                if !running {
                    if ui
                        .add(
                            egui::Button::new(self.t("启动本地反代", "Start proxy"))
                                .fill(egui::Color32::from_rgb(37, 132, 90)),
                        )
                        .clicked()
                    {
                        self.start_proxy();
                    }
                } else if ui
                    .add(
                        egui::Button::new(self.t("停止本地反代", "Stop proxy"))
                            .fill(egui::Color32::from_rgb(180, 70, 60)),
                    )
                    .clicked()
                {
                    self.stop_proxy();
                }
                if let Some(url) = &endpoint {
                    ui.label(format!("OpenAI Base: {url}"));
                    if ui.button(self.t("复制 OpenAI Base URL", "Copy OpenAI Base URL")).clicked() {
                        ui.ctx().copy_text(url.clone());
                        self.set_status("已复制反代地址", true);
                    }
                }
                if let Some(base) = &base_url {
                    ui.label(format!("Anthropic: {base}"));
                    if ui.button(self.t("复制 Anthropic Base", "Copy Anthropic Base")).clicked() {
                        ui.ctx().copy_text(base.clone());
                        self.set_status("已复制 Anthropic 地址", true);
                    }
                }
                if running && ui.button(self.t("刷新运行状态", "Refresh status")).clicked() {
                    self.refresh_proxy_status();
                }
            });
            if !self.proxy_status_text.is_empty() {
                ui.label(&self.proxy_status_text);
            }
            ui.weak(self.t(
                "OpenAI: GET /v1/models、POST /v1/chat/completions；Anthropic: POST /v1/messages（支持工具调用、流式 SSE，非流式自动聚合）。其他路径按上游协议透传，并自动跟随令牌刷新/401 重试。",
                "OpenAI: GET /v1/models, POST /v1/chat/completions; Anthropic: POST /v1/messages (tools + SSE; non-stream aggregated). Other paths are passed through; tokens reload automatically and 401 is retried.",
            ));
            ui.weak(self.t(
                "默认使用本机当前登录（文件变化自动刷新）；选中账号则使用该账号；勾选轮询则按请求在全部已保存账号间切换。配置档 workbuddy 会附带官方客户端请求头，generic 只注入鉴权头。",
                "Defaults to the local login (auto-reloads on file changes); a selected account uses that account; rotation cycles through all saved accounts per request. Profile 'workbuddy' adds official client headers, 'generic' injects only auth.",
            ));
        });

        ui.separator();
        ui.label(format!(
            "{}（{}）  {}: {}",
            self.t("已保存账号", "Saved accounts"),
            self.accounts.len(),
            self.t("目录", "dir"),
            self.accounts_dir.display()
        ));

        let mut new_selected: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("accounts_scroll")
            .max_height(230.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.accounts.is_empty() {
                    ui.add_space(8.0);
                    ui.label(self.t(
                        "还没有保存的账号。先登录 WorkBuddy，然后点击“导出当前登录为新账号...”。",
                        "No saved accounts yet. Sign in to WorkBuddy, then click \"Export current login...\".",
                    ));
                    return;
                }
                egui::Grid::new("accounts_grid")
                    .striped(true)
                    .num_columns(8)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for h in [
                            self.t("选择", "Pick"),
                            self.t("备注", "Label"),
                            self.t("昵称", "Nickname"),
                            self.t("手机号", "Phone"),
                            "UID",
                            self.t("导出时间", "Exported"),
                            self.t("令牌状态", "Token"),
                            "KeyId",
                        ] {
                            ui.strong(h);
                        }
                        ui.end_row();
                        for a in &self.accounts {
                            let selected = self.selected.as_deref() == Some(a.id.as_str());
                            if ui.radio(selected, "").clicked() {
                                new_selected = Some(a.id.clone());
                            }
                            if ui.selectable_label(selected, &a.label).clicked() {
                                new_selected = Some(a.id.clone());
                            }
                            ui.label(a.nickname.as_deref().unwrap_or("-"));
                            ui.label(a.phone.as_deref().unwrap_or("-"));
                            ui.label(a.uid.as_deref().unwrap_or("-"));
                            ui.label(format_ms(a.exported_at));
                            let access_ok = a.expires_at.map(|e| u128::from(e) > now_ms()).unwrap_or(true);
                            let text = format!(
                                "A:{} / R:{}",
                                remaining_text(a.expires_at),
                                expiry_text_short(a.refresh_expires_at)
                            );
                            if access_ok && a.refresh_expires_at.map(|e| u128::from(e) > now_ms()).unwrap_or(true) {
                                ui.colored_label(egui::Color32::from_rgb(20, 130, 60), text);
                            } else {
                                ui.colored_label(egui::Color32::from_rgb(180, 60, 50), text);
                            }
                            match &a.key_id {
                                Some(k) if is_known_key_id(k) => {
                                    ui.label(k);
                                }
                                Some(k) => {
                                    ui.colored_label(egui::Color32::from_rgb(200, 120, 20), format!("{k} ?"));
                                }
                                None => {
                                    ui.label("-");
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Some(id) = new_selected {
            self.selected = Some(id);
        }

        ui.add_space(4.0);
        let has_selected = self.selected.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(has_selected, |ui| {
                if ui
                    .add(
                        egui::Button::new(self.t("一键登录 WorkBuddy", "Login WorkBuddy"))
                            .fill(egui::Color32::from_rgb(37, 132, 90)),
                    )
                    .on_hover_text("把选中账号导入到 %USERPROFILE%\\.workbuddy 并启动 WorkBuddy")
                    .clicked()
                {
                    self.install_selected(TargetKind::WorkBuddy);
                }
                if ui
                    .add(
                        egui::Button::new(self.t("一键登录 WorkBuddy AI", "Login WorkBuddy AI"))
                            .fill(egui::Color32::from_rgb(45, 110, 170)),
                    )
                    .clicked()
                {
                    self.install_selected(TargetKind::WorkBuddyAi);
                }
                if ui.button(self.t("导入到自定义目录...", "Custom folder...")).clicked() {
                    self.install_selected(TargetKind::Custom);
                }
                if ui.button(self.t("校验选中账号", "Verify")).clicked() {
                    self.verify_selected();
                }
                if ui.button(self.t("解密到 JSON...", "Decrypt to JSON...")).clicked() {
                    self.decrypt_selected();
                }
                if ui
                    .button(self.t("解密并打开（关闭后自动删除）", "Decrypt & open (auto-delete)"))
                    .clicked()
                {
                    self.decrypt_and_cleanup();
                }
                if ui.button(self.t("重命名", "Rename")).clicked() {
                    if let Some(a) = self.selected_account() {
                        self.rename_state = Some((a.id.clone(), a.label.clone()));
                    }
                }
                if ui
                    .add(
                        egui::Button::new(self.t("删除", "Delete"))
                            .fill(egui::Color32::from_rgb(180, 70, 60)),
                    )
                    .clicked()
                {
                    if let Some(a) = self.selected_account() {
                        self.delete_confirm = Some((a.id.clone(), a.label.clone()));
                    }
                }
            });
        });

        ui.add_space(2.0);
        let (status_text, ok) = self.status.clone();
        let color = if ok {
            egui::Color32::from_rgb(20, 120, 60)
        } else {
            egui::Color32::from_rgb(180, 60, 50)
        };
        ui.colored_label(
            color,
            egui::RichText::new(format!("{}: {status_text}", self.t("状态", "Status"))).strong(),
        );

        ui.separator();
        ui.horizontal(|ui| {
            ui.strong(self.t("运行日志", "Log"));
            if ui.small_button(self.t("清空日志", "Clear")).clicked() {
                self.logs.clear();
            }
            let tray_lbl = self.t("关闭时最小化到托盘", "Close to tray");
            ui.checkbox(&mut self.minimize_to_tray, tray_lbl);
            ui.weak(self.t(
                "全局快捷键 Ctrl+Alt+W 显示/隐藏窗口；托盘菜单可快速切换账号",
                "Hotkey Ctrl+Alt+W toggles the window; tray menu switches accounts",
            ));
        });
        egui::ScrollArea::vertical()
            .id_salt("log_scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .max_height((ui.available_height() - 4.0).max(70.0))
            .show(ui, |ui| {
                if self.logs.is_empty() {
                    ui.weak("暂无日志");
                }
                for line in &self.logs {
                    ui.monospace(line);
                }
            });
    }

    fn handle_system_events(&mut self, ctx: &egui::Context) {
        // Handle tray events
        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            if matches!(
                event,
                tray_icon::TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } | tray_icon::TrayIconEvent::DoubleClick { .. }
            ) {
                self.show_window(ctx);
            }
        }
        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            let id = event.id.0.as_str().to_string();
            if id == "show" {
                self.show_window(ctx);
            } else if id == "quit" {
                self.quitting = true;
                self.stop_proxy();
                self.tray = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if let Some(acct_id) = id.strip_prefix("acct:") {
                if let Some(acct) = self
                    .accounts
                    .iter()
                    .find(|a| a.id == acct_id)
                    .cloned()
                {
                    self.log(format!("[托盘] 切换账号「{}」", acct.label));
                    let kind = if self.export_source == "workbuddy-ai" {
                        TargetKind::WorkBuddyAi
                    } else {
                        TargetKind::WorkBuddy
                    };
                    self.install_account(&acct.id, &acct.label, kind);
                }
            }
        }
        if win::hotkey_pressed() {
            self.toggle_window(ctx);
        }
        // Close request -> minimize to tray
        if ctx.input(|i| i.viewport().close_requested()) && self.minimize_to_tray && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.visible = false;
            self.log("[提示] 已最小化到系统托盘，点击托盘图标或按 Ctrl+Alt+W 恢复窗口。");
        }
        // Keep tray in sync with accounts
        self.rebuild_tray();
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn toggle_window(&mut self, ctx: &egui::Context) {
        if self.visible {
            self.visible = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            self.show_window(ctx);
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.locked {
            return;
        }
        // Export dialog
        if self.export_dialog {
            let mut open = true;
            let mut export = false;
            let mut cancel = false;
            egui::Window::new(self.t("导出当前登录为新账号", "Export current login"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("为当前登录的账号起一个备注名（同名会覆盖已有账号）:");
                    ui.add(egui::TextEdit::singleline(&mut self.export_label).desired_width(340.0));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("确定导出").clicked() {
                            export = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if !open || cancel {
                self.export_dialog = false;
            }
            if export {
                let label = self.export_label.trim().to_string();
                if label.is_empty() {
                    self.set_status("请填写账号备注", false);
                } else if self
                    .accounts
                    .iter()
                    .any(|a| a.label.eq_ignore_ascii_case(&label))
                {
                    self.export_dialog = false;
                    self.overwrite_confirm = Some(label);
                } else {
                    self.do_export();
                }
            }
        }

        if let Some(label) = self.overwrite_confirm.clone() {
            let mut do_it = false;
            let mut cancel = false;
            egui::Window::new("确认覆盖")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("已存在备注为「{label}」的账号，确定覆盖吗？"));
                    ui.horizontal(|ui| {
                        if ui.button("覆盖").clicked() {
                            do_it = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if do_it {
                self.overwrite_confirm = None;
                self.do_export();
            } else if cancel {
                self.overwrite_confirm = None;
            }
        }

        if let Some((id, label)) = self.delete_confirm.clone() {
            let mut do_it = false;
            let mut cancel = false;
            egui::Window::new("确认删除")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("确定删除账号「{label}」吗？该操作不可恢复。"));
                    ui.horizontal(|ui| {
                        if ui.button("确定删除").clicked() {
                            do_it = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if do_it {
                self.delete_confirm = None;
                match remove_account(&self.accounts_dir, self.vault_key.as_ref(), &id) {
                    Ok(meta) => {
                        self.log(format!("[完成] 已安全删除账号「{}」", meta.label));
                        self.set_status(format!("已删除账号「{}」", meta.label), true);
                        self.refresh();
                        self.rebuild_tray();
                    }
                    Err(err) => {
                        self.log(format!("[错误] 删除失败: {err:#}"));
                        self.set_status("删除失败", false);
                    }
                }
            } else if cancel {
                self.delete_confirm = None;
            }
        }

        if let Some((id, mut label)) = self.rename_state.clone() {
            let mut close = false;
            let mut submit = false;
            egui::Window::new("重命名账号")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("新的备注名:");
                    ui.add(egui::TextEdit::singleline(&mut label).desired_width(340.0));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("确定").clicked() {
                            submit = true;
                            close = true;
                        }
                        if ui.button("取消").clicked() {
                            close = true;
                        }
                    });
                });
            if submit {
                match rename_account(&self.accounts_dir, self.vault_key.as_ref(), &id, &label) {
                    Ok(meta) => {
                        self.log(format!("[完成] 账号已重命名为「{}」", meta.label));
                        self.set_status("重命名成功", true);
                        self.selected = Some(meta.id.clone());
                        self.refresh();
                        self.rebuild_tray();
                    }
                    Err(err) => {
                        self.log(format!("[错误] 重命名失败: {err:#}"));
                        self.set_status("重命名失败", false);
                    }
                }
            }
            if close {
                self.rename_state = None;
            } else {
                self.rename_state = Some((id, label));
            }
        }

        // Import old backup dialog
        if self.import_backup_dialog {
            let mut open = true;
            let mut submit = false;
            let mut cancel = false;
            egui::Window::new("导入旧版备份为新账号")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "来源: {}",
                        self.import_backup_path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default()
                    ));
                    ui.label("账号备注名:");
                    ui.add(egui::TextEdit::singleline(&mut self.import_backup_label).desired_width(360.0));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("导入").clicked() {
                            submit = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel || !open {
                self.import_backup_dialog = false;
            }
            if submit {
                self.do_import_backup();
            }
        }

        // Init vault dialog
        if self.init_vault_dialog {
            let mut open = true;
            let mut submit = false;
            let mut cancel = false;
            egui::Window::new("启用主密码保护")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("启用后，账号列表和登录文件将使用主密码（AES-256-GCM + PBKDF2）加密保存。");
                    ui.label("主密码至少 4 个字符；同一 Windows 用户下会保存 DPAPI 自动解锁密钥。");
                    ui.add_space(6.0);
                    ui.label("主密码:");
                    ui.add(egui::TextEdit::singleline(&mut self.new_pw).password(true).desired_width(320.0));
                    ui.label("再次输入:");
                    ui.add(egui::TextEdit::singleline(&mut self.new_pw2).password(true).desired_width(320.0));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("启用").clicked() {
                            submit = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel || !open {
                self.init_vault_dialog = false;
            }
            if submit {
                if self.new_pw.chars().count() < 4 {
                    self.set_status("主密码至少需要 4 个字符", false);
                } else if self.new_pw != self.new_pw2 {
                    self.set_status("两次输入的主密码不一致", false);
                } else {
                    match init_vault(&self.accounts_dir, &self.new_pw) {
                        Ok(key) => {
                            self.vault_key = Some(key);
                            self.new_pw.clear();
                            self.new_pw2.clear();
                            self.init_vault_dialog = false;
                            self.log("[成功] 已启用主密码保护，账号数据已加密存储。");
                            self.set_status("主密码保护已启用", true);
                            self.refresh();
                        }
                        Err(err) => {
                            self.log(format!("[错误] 启用主密码失败: {err:#}"));
                            self.set_status("启用主密码失败", false);
                        }
                    }
                }
            }
        }

        // Change password dialog
        if self.change_pw_dialog {
            let mut open = true;
            let mut submit = false;
            let mut cancel = false;
            egui::Window::new("修改主密码")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label("当前主密码（DPAPI 自动解锁时留空）:");
                    ui.add(egui::TextEdit::singleline(&mut self.change_pw_old).password(true).desired_width(320.0));
                    ui.label("新主密码:");
                    ui.add(egui::TextEdit::singleline(&mut self.change_pw_new).password(true).desired_width(320.0));
                    ui.label("再次输入新主密码:");
                    ui.add(egui::TextEdit::singleline(&mut self.change_pw_new2).password(true).desired_width(320.0));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("修改").clicked() {
                            submit = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel || !open {
                self.change_pw_dialog = false;
            }
            if submit {
                if self.change_pw_new.chars().count() < 4 {
                    self.set_status("新主密码至少需要 4 个字符", false);
                } else if self.change_pw_new != self.change_pw_new2 {
                    self.set_status("两次输入的新主密码不一致", false);
                } else {
                    let old_key = if self.change_pw_old.trim().is_empty() {
                        self.vault_key
                    } else {
                        unlock_vault_password(&self.accounts_dir, self.change_pw_old.trim()).ok()
                    };
                    let Some(old_key) = old_key else {
                        self.set_status("当前主密码不正确", false);
                        return;
                    };
                    match change_vault_password(&self.accounts_dir, &old_key, &self.change_pw_new) {
                        Ok(key) => {
                            self.vault_key = Some(key);
                            self.change_pw_old.clear();
                            self.change_pw_new.clear();
                            self.change_pw_new2.clear();
                            self.change_pw_dialog = false;
                            self.log("[成功] 主密码已修改，所有账号数据已重新加密。");
                            self.set_status("主密码修改成功", true);
                        }
                        Err(err) => {
                            self.log(format!("[错误] 修改主密码失败: {err:#}"));
                            self.set_status("修改主密码失败", false);
                        }
                    }
                }
            }
        }

        if self.disable_vault_confirm {
            let mut do_it = false;
            let mut cancel = false;
            egui::Window::new("移除主密码保护")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("确定移除主密码保护吗？账号库将恢复为普通本地文件。");
                    ui.horizontal(|ui| {
                        if ui.button("确定移除").clicked() {
                            do_it = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if do_it {
                self.disable_vault_confirm = false;
                if let Some(key) = self.vault_key {
                    match disable_vault(&self.accounts_dir, &key) {
                        Ok(()) => {
                            self.vault_key = None;
                            self.log("[完成] 已移除主密码保护。");
                            self.set_status("已移除主密码保护", true);
                            self.refresh();
                        }
                        Err(err) => {
                            self.log(format!("[错误] 移除失败: {err:#}"));
                            self.set_status("移除失败", false);
                        }
                    }
                }
            } else if cancel {
                self.disable_vault_confirm = false;
            }
        }

        // Clear vault confirm
        if self.clear_confirm {
            let mut do_it = false;
            let mut cancel = false;
            egui::Window::new("清空账号库")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("确定清空账号库中的所有账号吗？数据会被安全覆写后删除，不可恢复。");
                    ui.horizontal(|ui| {
                        if ui.button("确定清空").clicked() {
                            do_it = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if do_it {
                self.clear_confirm = false;
                match clear_accounts(&self.accounts_dir, self.vault_key.as_ref()) {
                    Ok(n) => {
                        self.log(format!("[完成] 已清空 {n} 个账号。"));
                        self.set_status(format!("已清空 {n} 个账号"), true);
                        self.refresh();
                        self.rebuild_tray();
                    }
                    Err(err) => {
                        self.log(format!("[错误] 清空失败: {err:#}"));
                        self.set_status("清空失败", false);
                    }
                }
            } else if cancel {
                self.clear_confirm = false;
            }
        }

        // Pack export / import dialog
        if let Some((is_export, mut path, mut password)) = self.pack_dialog.clone() {
            let mut open = true;
            let mut submit = false;
            let mut cancel = false;
            let title = if is_export {
                "导出加密账号库"
            } else {
                "导入加密账号库"
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    if is_export {
                        ui.label("将账号库中所有账号打包为一个加密文件（AES-256-GCM + PBKDF2）。");
                    } else {
                        ui.label("从加密打包文件导入账号（同名账号会被覆盖）。");
                    }
                    ui.label(if is_export { "输出文件:" } else { "打包文件:" });
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut path).desired_width(360.0));
                        if ui.button("浏览...").clicked() {
                            let dlg = if is_export {
                                rfd::FileDialog::new()
                                    .set_file_name("workbuddy-accounts.wbpk")
                                    .add_filter("WorkBuddy 账号库打包", &["wbpk", "json"])
                                    .save_file()
                            } else {
                                rfd::FileDialog::new()
                                    .add_filter("WorkBuddy 账号库打包", &["wbpk", "json"])
                                    .pick_file()
                            };
                            if let Some(p) = dlg {
                                path = p.display().to_string();
                            }
                        }
                    });
                    ui.label("打包密码（至少 4 个字符）:");
                    ui.add(
                        egui::TextEdit::singleline(&mut password)
                            .password(true)
                            .desired_width(360.0),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("确定").clicked() {
                            submit = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel || !open {
                self.pack_dialog = None;
            } else {
                self.pack_dialog = Some((is_export, path.clone(), password.clone()));
            }
            if submit {
                if path.trim().is_empty() {
                    self.set_status("请填写文件路径", false);
                } else if password.chars().count() < 4 {
                    self.set_status("打包密码至少 4 个字符", false);
                } else if is_export {
                    match export_pack(
                        &self.accounts_dir,
                        Path::new(path.trim()),
                        &password,
                        self.vault_key.as_ref(),
                    ) {
                        Ok(n) => {
                            self.log(format!("[成功] 已导出 {n} 个账号到 {}", path.trim()));
                            self.set_status("加密账号库导出完成", true);
                            self.pack_dialog = None;
                        }
                        Err(err) => {
                            self.log(format!("[错误] 导出账号库失败: {err:#}"));
                            self.set_status("导出账号库失败", false);
                        }
                    }
                } else {
                    match import_pack(
                        Path::new(path.trim()),
                        &self.accounts_dir,
                        &password,
                        self.vault_key.as_ref(),
                    ) {
                        Ok(n) => {
                            self.log(format!("[成功] 已导入 {n} 个账号"));
                            self.set_status("加密账号库导入完成", true);
                            self.pack_dialog = None;
                            self.refresh();
                            self.rebuild_tray();
                        }
                        Err(err) => {
                            self.log(format!("[错误] 导入账号库失败: {err:#}"));
                            self.set_status("导入账号库失败", false);
                        }
                    }
                }
            }
        }

        // Rollback dialog
        if self.rollback_dialog {
            let mut open = true;
            let mut do_it = false;
            let mut cancel = false;
            egui::Window::new("恢复历史登录备份")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "目标: {}（{}）",
                        target_dir_for(&self.rollback_target).display(),
                        self.rollback_target
                    ));
                    if self.rollback_list.is_empty() {
                        ui.label("没有可用的备份文件。");
                    } else {
                        ui.label("选择要恢复的备份（最新在前）:");
                        for (i, b) in self.rollback_list.iter().enumerate() {
                            let name = b.file_name().unwrap_or_default().to_string_lossy().to_string();
                            let selected = self.rollback_selected == Some(i);
                            if ui.radio(selected, name).clicked() {
                                self.rollback_selected = Some(i);
                            }
                        }
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.rollback_list.is_empty(), egui::Button::new("恢复所选备份"))
                            .clicked()
                        {
                            do_it = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel || !open {
                self.rollback_dialog = false;
            }
            if do_it {
                self.do_rollback();
            }
        }
    }

}
