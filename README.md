# WorkBuddy 登录凭据迁移工具

一个用于把 WorkBuddy 的登录状态从一台电脑迁移到另一台电脑（或另一个 WorkBuddy 配置目录）的 Windows 批处理工具。

脚本文件：`migrate-workbuddy-login.bat`

许可证：GNU General Public License v3.0 或更高版本（GPL-3.0-or-later）

---

## 功能简介

- 从当前用户目录导出 WorkBuddy 登录凭据
- 把登录凭据导入到目标 WorkBuddy 配置目录
- 自动备份目标原有登录文件
- 自动结束目标 WorkBuddy 相关进程
- 自动清理登出标记
- 导入完成后自动尝试启动目标 WorkBuddy

工具只迁移登录凭据文件，不迁移聊天记录、设备 ID、缓存等与设备绑定的数据。

---

## 目录结构

运行导出后，脚本所在目录会生成：

```text
.
├── migrate-workbuddy-login.bat
└── workbuddy-login-backup/
    ├── auth/
    │   └── workbuddy-desktop.info
    └── keyblob
```

说明：

- `auth/workbuddy-desktop.info`：核心登录凭据文件，包含访问令牌、刷新令牌、账号信息等加密字段
- `keyblob`：本地密钥封装文件，导出时一并复制，便于完整迁移

---

## 适用环境

- Windows
- 已安装并登录 WorkBuddy 或 WorkBuddy AI
- 支持目录：
  - WorkBuddy：`%USERPROFILE%\.workbuddy`
  - WorkBuddy AI：`%USERPROFILE%\.workbuddy-ai`
  - 自定义配置目录

当前测试过的 WorkBuddy 版本：

- 5.12.3
- 5.13.2

这两个 Windows 版本的登录凭据使用相同的保护密钥标识，因此直接复制登录文件通常即可生效。

---

## 使用方法

### 方式一：双击菜单操作（推荐）

#### 第一步：在源电脑导出

1. 确保源电脑上的 WorkBuddy 已登录
2. 双击运行 `migrate-workbuddy-login.bat`
3. 选择：

```text
[1] 导出本机登录状态
```

4. 看到 `[成功] 登录凭据已导出到:` 表示导出成功
5. 把整个脚本目录（包括 `migrate-workbuddy-login.bat` 和 `workbuddy-login-backup` 文件夹）复制到目标电脑

#### 第二步：在目标电脑导入

1. 完全退出目标电脑上的 WorkBuddy（包括托盘图标和后台进程）
2. 双击运行 `migrate-workbuddy-login.bat`
3. 按目标产品选择：

```text
[2] 导入到 WorkBuddy     (.workbuddy)
[3] 导入到 WorkBuddy AI  (.workbuddy-ai)
[4] 导入到自定义配置目录
```

4. 脚本会自动执行：

```text
[1/5] 结束 WorkBuddy 相关进程
[2/5] 备份目标原有登录文件为 .bak
[3/5] 写入新的登录凭据
[4/5] 删除登出标记
[5/5] 尝试启动目标 WorkBuddy
```

5. 启动目标 WorkBuddy，正常情况下会自动登录原账号

---

### 方式二：命令行操作

在脚本所在目录打开命令提示符：

```bat
migrate-workbuddy-login.bat export
migrate-workbuddy-login.bat install
migrate-workbuddy-login.bat install "D:\Users\目标用户\.workbuddy"
migrate-workbuddy-login.bat install "C:\Users\目标用户\.workbuddy-ai"
migrate-workbuddy-login.bat help
```

参数说明：

| 命令 | 作用 |
| --- | --- |
| `export` | 导出当前用户的 WorkBuddy 登录凭据到脚本目录 |
| `install` | 导入到默认目录 `%USERPROFILE%\.workbuddy` |
| `install <目录>` | 导入到指定的配置目录 |
| `help` | 显示命令行帮助 |

---

## 工作流程详解

### 导出流程

脚本会执行以下操作：

1. 读取：

```text
%USERPROFILE%\.workbuddy\auth\workbuddy-desktop.info
```

2. 复制到：

```text
<脚本目录>\workbuddy-login-backup\auth\workbuddy-desktop.info
```

3. 如果存在 `keyblob`，同时复制到：

```text
<脚本目录>\workbuddy-login-backup\keyblob
```

4. 不复制以下设备相关信息：

- `device-id`
- `device-id.machine`
- `login-device-nonce`
- `qimei-cache.json`
- `auth/workbuddy-desktop.device-report`
- `auth/workbuddy-desktop.info.migrated`

---

### 导入流程

脚本会执行以下操作：

1. 强制结束相关进程：

- `WorkBuddy.exe`
- `WorkBuddy-app.exe`
- `WorkBuddyUpdateService.exe`
- `WorkBuddy AI.exe`
- `workbuddy-editor-sdk-supervisor.exe`

2. 创建目标 `auth` 目录（如果不存在）

3. 如果目标已有登录文件，先备份：

```text
<目标目录>\auth\workbuddy-desktop.info.bak
```

4. 把备份的登录文件写入：

```text
<目标目录>\auth\workbuddy-desktop.info
```

5. 删除登出标记：

```text
<目标目录>\auth\workbuddy-desktop.info.logged-out
```

6. 尝试启动目标 WorkBuddy：

- WorkBuddy：`%LOCALAPPDATA%\Programs\WorkBuddy\WorkBuddy.exe`
- WorkBuddy AI：`%LOCALAPPDATA%\Programs\WorkBuddy AI\WorkBuddy AI.exe`

如果找不到程序入口，脚本会提示手动启动。

---

## 安全说明

- 登录凭据属于敏感信息，请勿把 `workbuddy-login-backup` 文件夹发送给不可信的人
- 迁移完成后，建议删除复制到目标电脑上的 `workbuddy-login-backup` 文件夹
- 脚本只读写本地文件，不会上传任何数据
- 目标原有登录文件会保留为 `.bak`，确认迁移成功后可自行删除
- 如果不再需要旧备份，建议及时清理

---

## 注意事项

### 1. 目标电脑上的 WorkBuddy 必须先退出

如果目标 WorkBuddy 正在运行，它可能在退出或运行过程中重写登录文件，导致迁移失败或登录状态被覆盖。

### 2. Refresh Token 轮换

同一份登录会话复制到多台电脑后，多端同时使用可能触发刷新令牌轮换，导致其中一端失效。

建议：

- 迁移前关闭源电脑上的 WorkBuddy
- 或者只在目标电脑上继续使用该登录状态

### 3. 令牌有效期

登录文件中包含 Access Token 和 Refresh Token：

- Access Token 有较短有效期
- Refresh Token 有效期更长，客户端会在使用过程中自动刷新

建议导出后尽快在目标电脑导入并启动一次 WorkBuddy。

### 4. 跨版本兼容性

当前 Windows 版的 5.12.3 和 5.13.2 已验证使用相同的密钥标识，直接复制登录文件可以工作。

如果目标版本未来修改了加密保护机制，导入后可能仍要求重新登录。此时可以：

1. 在目标电脑正常登录一次 WorkBuddy
2. 再重新导出、导入

---

## 常见问题

### Q1：导出时提示找不到源登录文件

检查：

```text
%USERPROFILE%\.workbuddy\auth\workbuddy-desktop.info
```

是否存在，并确认当前用户已经在本机登录 WorkBuddy。

### Q2：导入时提示无法写入

可能原因：

- 目标 WorkBuddy 没有完全退出
- 当前命令行没有写入权限
- 目标目录被安全软件保护

处理方法：

1. 手动退出 WorkBuddy 和托盘进程
2. 以管理员身份运行命令提示符
3. 重新执行导入

### Q3：导入后仍要求登录

可能原因：

- Access Token 已过期
- Refresh Token 已失效或已被其他端轮换
- 目标版本加密方式不同
- 导入过程中目标程序覆盖了文件

处理方法：

1. 确认目标 WorkBuddy 已完全退出后再导入
2. 启动目标 WorkBuddy 等待自动刷新
3. 仍失败时在目标端正常登录一次

### Q4：WorkBuddy AI 和 WorkBuddy 可以互用吗

两者配置目录不同：

- WorkBuddy：`%USERPROFILE%\.workbuddy`
- WorkBuddy AI：`%USERPROFILE%\.workbuddy-ai`

脚本中提供了对应选项，但请确保目标产品确实使用该配置目录。

---

## 自定义目标目录

如果 WorkBuddy 使用了非默认配置目录，可以在菜单中选择：

```text
[4] 导入到自定义配置目录
```

然后输入包含 `auth` 子目录的配置目录，例如：

```text
D:\Users\张三\.workbuddy
```

也可以使用命令行：

```bat
migrate-workbuddy-login.bat install "D:\Users\张三\.workbuddy"
```

---

## 卸载/恢复

如果导入后想恢复目标电脑原来的登录状态：

1. 关闭 WorkBuddy
2. 删除或重命名：

```text
<目标目录>\auth\workbuddy-desktop.info
```

3. 把备份文件改回原名：

```text
<目标目录>\auth\workbuddy-desktop.info.bak
→
<目标目录>\auth\workbuddy-desktop.info
```

4. 重新启动 WorkBuddy

---

## 脚本菜单说明

```text
[1] 导出本机登录状态
[2] 导入到 WorkBuddy     (.workbuddy)
[3] 导入到 WorkBuddy AI  (.workbuddy-ai)
[4] 导入到自定义配置目录
[0] 退出
```

> 批处理脚本以 GBK（代码页 936）编码保存并使用 CRLF 换行，请勿将其转存为 UTF-8，否则中文 Windows 的 `cmd.exe` 可能解析异常。

---

## 进阶工具（Rust 引擎 + 原生 GUI exe + 多账号）

除批处理脚本外，项目还提供一个用 Rust 编写的命令行引擎和一个独立的原生图形界面程序 `workbuddy-gui.exe`。两者都用 Rust 编译为单个 exe，启动快、无需 .NET / PowerShell / Python 等运行时。

### 组件一览

```text
.
├── migrate-workbuddy-login.bat      # 零依赖批处理脚本
├── start-gui.cmd                    # 双击启动图形界面（优先启动 workbuddy-gui.exe）
├── Cargo.toml / src/lib.rs          # 共享核心库（加密、迁移引擎、多账号存储）
├── src/main.rs                      # Rust 命令行引擎 workbuddy-migrate
├── src/bin/gui.rs                   # 原生图形界面 workbuddy-gui（基于 egui/eframe）
├── gui/WorkBuddy-Migrate-Gui.ps1    # 旧版 PowerShell 图形界面（保留作回退）
└── scripts/
    ├── build-release.ps1            # 构建发布产物（dist + zip + SHA256）
    ├── install.ps1                  # 安装到当前用户并加入 PATH
    └── publish.ps1                  # 发布到 GitHub Releases
```

### 1. Rust 引擎 `workbuddy-migrate`

需要 [Rust 工具链](https://rustup.rs/) 构建：

```bat
cargo build --release
cargo test
```

生成两个程序：

- `target\release\workbuddy-migrate.exe`：命令行引擎
- `target\release\workbuddy-gui.exe`：原生图形界面（单 exe）

#### 命令列表

| 命令 | 说明 |
| --- | --- |
| `export` | 导出当前用户登录凭据到备份目录 |
| `install [备份目录]` | 校验备份后导入目标 WorkBuddy；支持 `--kind`、`--target-dir`、`--no-launch`、`--account`、`--accounts-dir` |
| `restore` | 用 `.bak` 恢复目标原来的登录文件，可选 `--launch` |
| `verify [备份路径]` | 校验登录文件结构和信封 `keyId`，可选解密校验令牌是否过期 |
| `decrypt [备份路径]` | 解密登录字段，输出明文 JSON（敏感，注意保管） |
| `accounts list` | 列出多账号库中保存的账号 |
| `accounts export` | 把当前登录导出为多账号库中的一个账号 |
| `accounts rename` | 重命名账号备注 |
| `accounts remove` | 删除已保存账号 |
| `gui` | 启动同级目录下的 `workbuddy-gui.exe` |

#### 使用示例

```bat
rem 导出
workbuddy-migrate export --out workbuddy-login-backup

rem 导入到默认 WorkBuddy
workbuddy-migrate install workbuddy-login-backup

rem 导入到 WorkBuddy AI，且不自动启动
workbuddy-migrate install workbuddy-login-backup --kind workbuddy-ai --no-launch

rem 导入到自定义目录
workbuddy-migrate install workbuddy-login-backup --target-dir "D:\Users\张三\.workbuddy" --kind custom

rem 校验结构
workbuddy-migrate verify workbuddy-login-backup

rem 带密钥校验（显示令牌是否过期、导航字段）
set WORKBUDDY_AT_REST_KEY=<at-rest 密钥 base64>
workbuddy-migrate verify workbuddy-login-backup

rem 解密到文件
workbuddy-migrate decrypt workbuddy-login-backup --out workbuddy-decrypted.json

rem 用 .bak 恢复目标登录文件
workbuddy-migrate restore
```

#### 多账号管理

多账号库默认目录（按优先级）：

1. 环境变量 `WORKBUDDY_ACCOUNTS_DIR`
2. 程序 exe 所在目录下的 `workbuddy-accounts`

目录结构：

```text
workbuddy-accounts/
├── index.json                 # 账号索引与元数据
└── <账号ID>/
    ├── meta.json              # 该账号的备注、昵称、手机号、UID、导出时间等
    ├── keyblob                # 可选
    └── auth/
        └── workbuddy-desktop.info
```

常用命令：

```bat
rem 把当前 WorkBuddy 登录导出为名为“主账号”的账号（同名会覆盖）
workbuddy-migrate accounts export --label "主账号"

rem 把当前 WorkBuddy AI 登录导出为另一个账号
workbuddy-migrate accounts export --config-dir "%USERPROFILE%\.workbuddy-ai" --label "工作号"

rem 指定账号库目录，并带上密钥以解析昵称/手机号
workbuddy-migrate accounts export --label "主账号" --dir D:\wb-accounts --key <base64>

rem 列出已保存账号（加 --json 输出 JSON）
workbuddy-migrate accounts list

rem 用已保存账号直接登录 WorkBuddy / WorkBuddy AI
workbuddy-migrate install --account "主账号" --kind workbuddy
workbuddy-migrate install --account "主账号" --kind workbuddy-ai

rem 重命名 / 删除账号
workbuddy-migrate accounts rename "主账号" "个人号"
workbuddy-migrate accounts remove "个人号"
```

密码学说明：账号库只保存 WorkBuddy 原始加密后的登录文件，不会额外以明文存储令牌；`meta.json` 里的昵称、手机号只有在提供密钥时才会写入，否则尝试从 `account-snapshot.json` 读取昵称。

#### 关于 `at-rest` 密钥

- 密钥通过 `--key <base64>` 或环境变量 `WORKBUDDY_AT_REST_KEY` 传入
- 程序使用密钥的 SHA-256 作为保护密钥，并取摘要前 16 位十六进制作为 `keyId`
- 加密字段采用 AES-256-GCM，信封 AAD 遵循 WorkBuddy `WBEV1` 格式
- 如果未提供密钥，`verify` 仍然可以校验文件结构、字段数量、`keyId` 和元数据中的过期时间

#### 日志

- 操作日志默认写入 `%TEMP%\workbuddy-migrate.log`
- 可通过环境变量 `WORKBUDDY_MIGRATE_LOG` 指定日志文件位置

### 2. 原生图形界面 `workbuddy-gui.exe`

`workbuddy-gui.exe` 是用 Rust + egui/eframe 编译的独立原生 GUI，单个 exe 即可运行，启动快、无需额外运行时。中文界面，自动加载系统自带的微软雅黑字体。

启动方式：

- 双击 `dist\workbuddy-gui.exe`（或项目根目录的 `start-gui.cmd`）
- 或命令行运行 `workbuddy-migrate gui`

#### 多账号登录功能

界面维护一个本地“账号库”（默认在 exe 同级的 `workbuddy-accounts\`），可以保存多个 WorkBuddy 账号并在它们之间一键切换：

1. 先登录需要保存的账号，点击 **导出当前登录为新账号...**，填写备注名（如“主账号”“工作号”）
2. 账号会出现在列表中，显示备注、昵称、手机号、UID、导出时间和令牌有效期状态
3. 选中某个账号后：
   - **一键登录 WorkBuddy**：写入 `%USERPROFILE%\.workbuddy` 并启动 WorkBuddy
   - **一键登录 WorkBuddy AI**：写入 `%USERPROFILE%\.workbuddy-ai` 并启动 WorkBuddy AI
   - **导入到自定义目录...**：选择任意包含 `auth` 的配置目录
4. 需要切换账号时，直接选中另一个账号再点“一键登录”即可

其他功能：

| 元素 | 说明 |
| --- | --- |
| 顶部状态 | 显示当前 WorkBuddy / WorkBuddy AI 的登录状态和 UID |
| 加密密钥输入框 | 可选；导出时用于解析昵称/手机号，校验/解密时用于解密令牌；可勾选“显示” |
| 来源下拉框 | 选择从 WorkBuddy 还是 WorkBuddy AI 导出当前登录 |
| 刷新 / 打开账号库目录 | 重新读取账号列表 / 在资源管理器中打开账号库 |
| 校验选中账号 | 校验结构、keyId、元数据过期时间；填写密钥时进一步解密验证令牌 |
| 解密到 JSON... | 导出明文 JSON（包含令牌，注意保管） |
| 重命名 / 删除 | 修改备注名 / 删除账号备份（删除前会确认） |
| 运行日志 | 实时显示每一步结果，可清空 |

> 账号库包含登录令牌，请勿把 `workbuddy-accounts\` 目录分享给他人。`workbuddy-login-backup\` 与 `workbuddy-accounts\` 都已在 `.gitignore` 中忽略。

旧版 PowerShell 图形界面 `gui\WorkBuddy-Migrate-Gui.ps1` 保留作为回退方案（当 `workbuddy-gui.exe` 不存在时，`start-gui.cmd` 会使用它）。

### 3. 自动构建与发布脚本

#### 构建发布产物

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

执行内容：

1. 运行 `cargo test`（可用 `-SkipTests` 跳过）
2. 执行 `cargo build --release`
3. 在 `dist\` 下汇总 `workbuddy-migrate.exe`、`workbuddy-gui.exe`、批处理脚本、`start-gui.cmd`、回退 GUI 脚本、README、LICENSE
4. 生成 `dist\SHA256SUMS.txt`（包含两个 exe 的 SHA-256）
5. 打包 `workbuddy-login-migration-win-x64.zip`

#### 安装到当前用户

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1
# 需要顺便重新构建时加 -Build
```

脚本会：

- 复制 `workbuddy-migrate.exe`、`workbuddy-gui.exe`、`start-gui.cmd` 等到 `%LOCALAPPDATA%\Programs\WorkBuddy-Login-Migrate`
- 将该目录加入当前用户 PATH
- 账号库默认位于程序所在目录的 `workbuddy-accounts\`（可用环境变量 `WORKBUDDY_ACCOUNTS_DIR` 覆盖）

#### 发布到 GitHub Releases

需要先完成 `gh auth login`：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\publish.ps1 -Tag v0.3.0
```

脚本会调用 `build-release.ps1`，然后：

- 如果 Release 不存在：`gh release create`
- 如果 Release 已存在：`gh release upload --clobber` 覆盖上传
- 上传 `workbuddy-login-migration-win-x64.zip` 与 `SHA256SUMS.txt`

---

## 开源许可证

本项目采用 **GNU General Public License v3.0 或更高版本（GPL-3.0-or-later）** 开源。

- 许可证全文见项目根目录下的 [`LICENSE`](LICENSE) 文件
- 你也可以在 <https://www.gnu.org/licenses/gpl-3.0.html> 查看 GPLv3 说明

```text
Copyright (C) 2026 BA8BCW

This program is free software: you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation, either version 3 of the License, or
(at your option) any later version.

This program is distributed in the hope that it will be useful,
but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
GNU General Public License for more details.

You should have received a copy of the GNU General Public License
along with this program.  If not, see <https://www.gnu.org/licenses/>.
```
