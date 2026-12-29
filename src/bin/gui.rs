#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// WorkBuddy 登录凭据迁移工具 - 原生 Rust 图形界面（单 exe，无需外部运行时）

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use eframe::egui;
use workbuddy_migrate::*;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("WorkBuddy 登录凭据迁移工具")
            .with_inner_size([1080.0, 780.0])
            .with_min_inner_size([900.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "WorkBuddy 登录凭据迁移工具",
        options,
        Box::new(|cc| {
            setup_fonts(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
}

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
            fonts
                .font_data
                .insert("cjk".to_owned(), Arc::new(data));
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

fn expiry_text(exp: Option<u64>) -> &'static str {
    match exp {
        None => "未知",
        Some(e) if u128::from(e) > now_ms() => "有效",
        Some(_) => "已过期",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    WorkBuddy,
    WorkBuddyAi,
    Custom,
}

struct App {
    accounts_dir: PathBuf,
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
    logs: Vec<String>,
    status: (String, bool),
    current_workbuddy_uid: Option<String>,
    current_ai_uid: Option<String>,
}

impl App {
    fn new() -> Self {
        let accounts_dir = default_accounts_dir();
        let mut app = Self {
            accounts_dir,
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
            logs: Vec::new(),
            status: ("就绪".to_string(), true),
            current_workbuddy_uid: None,
            current_ai_uid: None,
        };
        app.log(format!("账号库目录: {}", app.accounts_dir.display()));
        app.log("提示：账号备份包含登录令牌，请勿分享账号库目录。");
        app.refresh();
        app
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

    fn log_lines(&mut self, lines: Vec<String>) {
        for l in lines {
            self.log(l);
        }
    }

    fn set_status(&mut self, msg: impl Into<String>, ok: bool) {
        self.status = (msg.into(), ok);
    }

    fn refresh(&mut self) {
        self.accounts = list_accounts(&self.accounts_dir);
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
        match export_account(&config_dir, &self.accounts_dir, &label, key_opt) {
            Ok(meta) => {
                self.log(format!(
                    "[成功] 已保存账号「{}」（昵称: {}，UID: {}）",
                    meta.label,
                    meta.nickname.as_deref().unwrap_or("-"),
                    meta.uid.as_deref().unwrap_or("-")
                ));
                self.selected = Some(meta.id.clone());
                self.export_label.clear();
                self.export_dialog = false;
                self.set_status(format!("已导出账号「{}」", meta.label), true);
                self.refresh();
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
        let backup_dir = account_backup_dir(&self.accounts_dir, &acct.id);
        let kind_str = match kind {
            TargetKind::WorkBuddy => "workbuddy",
            TargetKind::WorkBuddyAi => "workbuddy-ai",
            TargetKind::Custom => "custom",
        };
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
            _ => default_config_dir(kind_str),
        };
        self.log(format!(
            "===== 正在导入账号「{}」到 {} =====",
            acct.label,
            target_dir.display()
        ));
        let mut lines = Vec::new();
        let no_launch = kind == TargetKind::Custom;
        let result = install_credential(&backup_dir, &target_dir, kind_str, no_launch, |l| {
            lines.push(l.to_string())
        });
        self.log_lines(lines);
        match result {
            Ok(path) => {
                self.log(format!("[成功] 登录凭据已写入: {}", path.display()));
                self.set_status(format!("账号「{}」已导入", acct.label), true);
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
        let auth_path = account_auth_path(&self.accounts_dir, &acct.id);
        self.log(format!("===== 校验账号「{}」 =====", acct.label));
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
        if let Some(exp) = meta.expires_at_ms {
            self.log(format!(
                "        Access 元数据过期时间: {}（{}）",
                format_ms(exp),
                expiry_text(Some(exp))
            ));
        }
        if let Some(exp) = meta.refresh_expires_at_ms {
            self.log(format!(
                "        Refresh 元数据过期时间: {}（{}）",
                format_ms(exp),
                expiry_text(Some(exp))
            ));
        }

        let key = self.key_input.trim().to_string();
        if key.is_empty() {
            self.log("        未填写密钥，仅校验结构。填写密钥可解密验证令牌。");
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
            self.set_status("请先在密钥输入框中填写 at-rest 密钥", false);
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
        let auth_path = account_auth_path(&self.accounts_dir, &acct.id);
        match decrypt_auth_file(&auth_path, &key) {
            Ok(value) => match serde_json::to_string_pretty(&value)
                .map_err(anyhow::Error::from)
                .and_then(|text| fs::write(&path, text).map_err(anyhow::Error::from))
            {
                Ok(()) => {
                    self.log(format!("[成功] 解密结果已写入: {}", path.display()));
                    self.log("[警告] 该文件包含明文登录令牌，使用后请及时删除。");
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

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_visuals(egui::Visuals::light());
        let mut style = (*ctx.style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        ctx.set_style(style);

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("WorkBuddy 登录凭据迁移工具");
            ui.horizontal(|ui| {
                ui.label("当前 WorkBuddy:");
                if let Some(uid) = &self.current_workbuddy_uid {
                    ui.colored_label(egui::Color32::from_rgb(20, 130, 60), format!("已登录（UID {uid}）"));
                } else {
                    ui.colored_label(egui::Color32::from_rgb(180, 60, 50), "未登录");
                }
                ui.separator();
                ui.label("WorkBuddy AI:");
                if let Some(uid) = &self.current_ai_uid {
                    ui.colored_label(egui::Color32::from_rgb(20, 130, 60), format!("已登录（UID {uid}）"));
                } else {
                    ui.colored_label(egui::Color32::GRAY, "未登录");
                }
            });

            ui.horizontal(|ui| {
                ui.label("加密密钥（可选）:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.key_input)
                        .password(!self.show_key)
                        .desired_width(520.0)
                        .hint_text("Base64 at-rest 密钥，用于导出时读取昵称/手机和校验解密"),
                );
                ui.checkbox(&mut self.show_key, "显示");
            });

            ui.separator();

            ui.horizontal(|ui| {
                ui.label("来源:");
                egui::ComboBox::from_id_salt("export_source")
                    .selected_text(match self.export_source.as_str() {
                        "workbuddy-ai" => "WorkBuddy AI (.workbuddy-ai)",
                        _ => "WorkBuddy (.workbuddy)",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.export_source, "workbuddy".to_string(), "WorkBuddy (.workbuddy)");
                        ui.selectable_value(&mut self.export_source, "workbuddy-ai".to_string(), "WorkBuddy AI (.workbuddy-ai)");
                    });
                if ui.button("导出当前登录为新账号...").clicked() {
                    if self.export_label.trim().is_empty() {
                        let existing = self.accounts.len();
                        self.export_label = format!("账号{}", existing + 1);
                    }
                    self.export_dialog = true;
                }
                if ui.button("刷新").clicked() {
                    self.refresh();
                    self.set_status("已刷新账号列表", true);
                }
                if ui.button("打开账号库目录").clicked() {
                    let _ = fs::create_dir_all(&self.accounts_dir);
                    let _ = Command::new("explorer").arg(&self.accounts_dir).spawn();
                }
            });

            ui.separator();
            ui.label(format!("已保存账号（{} 个）  目录: {}", self.accounts.len(), self.accounts_dir.display()));

            let mut new_selected: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("accounts_scroll")
                .max_height(250.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if self.accounts.is_empty() {
                        ui.add_space(8.0);
                        ui.label("还没有保存的账号。先登录 WorkBuddy，然后点击“导出当前登录为新账号...”。");
                        return;
                    }
                    egui::Grid::new("accounts_grid")
                        .striped(true)
                        .num_columns(7)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            ui.strong("选择");
                            ui.strong("备注");
                            ui.strong("昵称");
                            ui.strong("手机号");
                            ui.strong("UID");
                            ui.strong("导出时间");
                            ui.strong("令牌状态");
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
                                let access_ok = a
                                    .expires_at
                                    .map(|e| u128::from(e) > now_ms())
                                    .unwrap_or(true);
                                let text = format!(
                                    "Access {} / Refresh {}",
                                    expiry_text(a.expires_at),
                                    expiry_text(a.refresh_expires_at)
                                );
                                if access_ok {
                                    ui.colored_label(egui::Color32::from_rgb(20, 130, 60), text);
                                } else {
                                    ui.colored_label(egui::Color32::from_rgb(180, 60, 50), text);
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
                        .add(egui::Button::new("一键登录 WorkBuddy").fill(egui::Color32::from_rgb(37, 132, 90)))
                        .on_hover_text("把选中账号导入到 %USERPROFILE%\\.workbuddy 并启动 WorkBuddy")
                        .clicked()
                    {
                        self.install_selected(TargetKind::WorkBuddy);
                    }
                    if ui
                        .add(egui::Button::new("一键登录 WorkBuddy AI").fill(egui::Color32::from_rgb(45, 110, 170)))
                        .on_hover_text("把选中账号导入到 %USERPROFILE%\\.workbuddy-ai 并启动 WorkBuddy AI")
                        .clicked()
                    {
                        self.install_selected(TargetKind::WorkBuddyAi);
                    }
                    if ui.button("导入到自定义目录...").clicked() {
                        self.install_selected(TargetKind::Custom);
                    }
                    if ui.button("校验选中账号").clicked() {
                        self.verify_selected();
                    }
                    if ui.button("解密到 JSON...").clicked() {
                        self.decrypt_selected();
                    }
                    if ui.button("重命名").clicked() {
                        if let Some(a) = self.selected_account() {
                            self.rename_state = Some((a.id.clone(), a.label.clone()));
                        }
                    }
                    if ui
                        .add(egui::Button::new("删除").fill(egui::Color32::from_rgb(180, 70, 60)))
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
            ui.colored_label(color, egui::RichText::new(format!("状态: {status_text}")).strong());

            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("运行日志");
                if ui.small_button("清空日志").clicked() {
                    self.logs.clear();
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("log_scroll")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .max_height((ui.available_height() - 4.0).max(80.0))
                .show(ui, |ui| {
                    if self.logs.is_empty() {
                        ui.weak("暂无日志");
                    }
                    for line in &self.logs {
                        ui.monospace(line);
                    }
                });
        });

        // ---------- 导出对话框 ----------
        if self.export_dialog {
            let mut open = true;
            egui::Window::new("导出当前登录为新账号")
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
                            let label = self.export_label.trim().to_string();
                            if label.is_empty() {
                                self.set_status("请填写账号备注", false);
                            } else if self
                                .accounts
                                .iter()
                                .any(|a| a.label.eq_ignore_ascii_case(&label))
                            {
                                self.overwrite_confirm = Some(label);
                            } else {
                                self.do_export();
                            }
                        }
                        if ui.button("取消").clicked() {
                            self.export_dialog = false;
                        }
                    });
                });
            if !open {
                self.export_dialog = false;
            }
        }

        // ---------- 覆盖确认 ----------
        if let Some(label) = self.overwrite_confirm.clone() {
            egui::Window::new("确认覆盖")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("已存在备注为「{label}」的账号，确定覆盖吗？"));
                    ui.horizontal(|ui| {
                        if ui.button("覆盖").clicked() {
                            self.overwrite_confirm = None;
                            self.do_export();
                        }
                        if ui.button("取消").clicked() {
                            self.overwrite_confirm = None;
                        }
                    });
                });
        }

        // ---------- 删除确认 ----------
        if let Some((id, label)) = self.delete_confirm.clone() {
            egui::Window::new("确认删除")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("确定删除账号「{label}」吗？该操作不可恢复。"));
                    ui.horizontal(|ui| {
                        if ui.button("确定删除").clicked() {
                            self.delete_confirm = None;
                            match remove_account(&self.accounts_dir, &id) {
                                Ok(meta) => {
                                    self.log(format!("[完成] 已删除账号「{}」", meta.label));
                                    self.set_status(format!("已删除账号「{}」", meta.label), true);
                                    self.refresh();
                                }
                                Err(err) => {
                                    self.log(format!("[错误] 删除失败: {err:#}"));
                                    self.set_status("删除失败", false);
                                }
                            }
                        }
                        if ui.button("取消").clicked() {
                            self.delete_confirm = None;
                        }
                    });
                });
        }

        // ---------- 重命名对话框 ----------
        if let Some((id, label)) = self.rename_state.clone() {
            let mut new_label = label;
            let mut close = false;
            egui::Window::new("重命名账号")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("新的备注名:");
                    ui.add(egui::TextEdit::singleline(&mut new_label).desired_width(340.0));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("确定").clicked() {
                            match rename_account(&self.accounts_dir, &id, &new_label) {
                                Ok(meta) => {
                                    self.log(format!("[完成] 账号已重命名为「{}」", meta.label));
                                    self.set_status("重命名成功", true);
                                    self.selected = Some(meta.id.clone());
                                }
                                Err(err) => {
                                    self.log(format!("[错误] 重命名失败: {err:#}"));
                                    self.set_status("重命名失败", false);
                                }
                            }
                            close = true;
                        }
                        if ui.button("取消").clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.rename_state = None;
                self.refresh();
            } else {
                // Keep the edited text for the next frame.
                self.rename_state = Some((id, new_label));
            }
        }

        // 让界面在空闲时也能及时刷新过期状态（每秒刷新一次即可）
        ctx.request_repaint_after(std::time::Duration::from_secs(30));
        let _ = UNIX_EPOCH;
    }
}
