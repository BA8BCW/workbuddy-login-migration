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

## 进阶工具（Rust 引擎 + 原生 GUI exe + 多账号 + 本地 OpenAI / Anthropic 反代）

除批处理脚本外，项目还提供一个用 Rust 编写的命令行引擎、一个独立的原生图形界面程序 `workbuddy-gui.exe`，以及内置的本地反向代理（OpenAI / Anthropic 协议转换 + WorkBuddy 透传）。全部用 Rust 编译为单个 exe，启动快、无需 .NET / PowerShell / Python 等运行时。

### 组件一览

```text
.
├── migrate-workbuddy-login.bat      # 零依赖批处理脚本
├── start-gui.cmd                    # 双击启动图形界面（优先启动 workbuddy-gui.exe）
├── Cargo.toml / build.rs            # 构建配置、Windows 图标与版本资源
├── assets/workbuddy.ico             # 程序图标
├── src/lib.rs                       # 共享核心库（加密、迁移引擎、历史回滚、自动发现）
├── src/accounts.rs                  # 多账号库、主密码加密、DPAPI、加密打包
├── src/proxy.rs                     # 本地反代：OpenAI / Anthropic 协议转换 + WorkBuddy 透传
├── src/main.rs                      # Rust 命令行引擎 workbuddy-migrate
├── src/bin/gui.rs                   # 原生图形界面 workbuddy-gui（基于 egui/eframe）
├── tests/proxy_integration.rs       # 反代端到端测试（模拟上游、多账号轮换、鉴权、重试）
├── tests/proxy_cli.rs               # 反代命令行入口冒烟测试
├── gui/WorkBuddy-Migrate-Gui.ps1    # 旧版 PowerShell 图形界面（保留作回退）
├── .github/workflows/ci.yml         # GitHub Actions：测试、构建、标签自动发布
├── CHANGELOG.md / SECURITY.md / CONTRIBUTING.md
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
| `install [备份目录]` | 校验备份后原子写入目标 WorkBuddy；支持 `--kind`、`--target-dir`、`--no-launch`、`--account`、`--accounts-dir`、`--vault-password` |
| `restore` | 用 `.bak` 或历史备份恢复目标原来的登录文件；`--list` 列出全部历史，`--backup-file <路径>` 指定版本，`--launch` 恢复后启动 |
| `verify [备份路径]` | 校验登录文件结构、`keyId` 兼容性和过期时间，可选解密校验令牌；`--json` 输出机器可读结果 |
| `decrypt [备份路径]` | 解密登录字段，输出明文 JSON（敏感，注意保管）；写文件时自动收紧文件 ACL |
| `accounts list` | 列出多账号库中保存的账号（`--json`、`--vault-password`） |
| `accounts export` | 把当前登录导出为账号；自动记录客户端版本与 `keyId` 兼容性 |
| `accounts import <路径>` | 把旧版 `workbuddy-login-backup` 目录或登录文件导入为账号 |
| `accounts rename` / `accounts remove` / `accounts clear --yes` | 重命名 / 安全删除 / 清空账号库 |
| `accounts init-vault --password <pw>` | 启用主密码保护（AES-256-GCM + PBKDF2 + DPAPI 自动解锁） |
| `accounts change-password --new-password <pw>` | 修改主密码并重新加密全部账号 |
| `accounts disable-vault` | 移除主密码保护，恢复为普通本地文件 |
| `accounts pack-export --out <文件> --password <pw>` | 把整个账号库导出为加密打包文件，便于换电脑 |
| `accounts pack-import --file <文件> --password <pw>` | 从加密打包文件导入账号 |
| `proxy` | 启动本地反代：OpenAI / Anthropic 兼容接口、WorkBuddy 透传、多账号轮换（见下文） |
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

#### 账号库主密码保护（保险库）

未启用主密码时，账号库只是普通本地文件（依赖 Windows 账户目录权限）。可启用主密码保护：

```bat
rem 启用主密码（至少 4 个字符），现有账号会自动迁移为密文
workbuddy-migrate accounts init-vault --password "your-master-password"

rem 之后访问账号库需要提供主密码（命令行参数或环境变量均可）
set WORKBUDDY_VAULT_PASSWORD=your-master-password
workbuddy-migrate accounts list
workbuddy-migrate install --account "主账号"

rem 修改主密码 / 移除主密码保护
workbuddy-migrate accounts change-password --new-password "new-password"
workbuddy-migrate accounts disable-vault
```

启用后账号库目录变化：

```text
workbuddy-accounts/
├── vault.json          # 盐值、迭代次数、密钥验证器（无法从中还原密码）
├── vault.dpapi         # Windows DPAPI 保护的解锁密钥（同一 Windows 用户自动解锁）
├── index.enc           # AES-256-GCM 加密的账号索引与元数据
└── <账号ID>/
    ├── auth.enc        # AES-256-GCM 加密的登录文件
    └── keyblob.enc     # 可选
```

- 主密码通过 PBKDF2-HMAC-SHA256（120,000 次迭代、随机盐）派生 256 位密钥
- 每个密文使用独立随机 nonce，AAD 绑定账号 ID，防止密文在账号间替换
- 同一 Windows 用户下会通过 DPAPI 保存解锁密钥，GUI 可自动解锁；换电脑或换用户后需输入主密码
- 支持 `WORKBUDDY_VAULT_PASSWORD` 环境变量，避免在主密码出现在命令历史中

#### 换电脑：加密账号库打包

```bat
rem 导出整个账号库为带密码的加密打包文件（AES-256-GCM + PBKDF2）
workbuddy-migrate accounts pack-export --out D:\workbuddy-accounts.wbpk --password "pack-password"

rem 在另一台电脑导入（同名账号会被覆盖）
workbuddy-migrate accounts pack-import --file D:\workbuddy-accounts.wbpk --password "pack-password"
```

#### 原子导入、多版本回滚与自动发现

- 导入时先写同目录临时文件再原子替换，失败自动回滚到导入前内容（最多重试 10 次）
- 每次导入前自动备份原有登录文件：
  - `.bak`：最近一次的备份（兼容旧版 `restore`）
  - `.bak.<UTC时间戳>`：历史版本，保留最近 10 份
- 导入前会结束 WorkBuddy 相关进程并等待其真正退出；若仍无法结束会明确报错
- 自动通过注册表卸载项和常见目录发现 WorkBuddy / WorkBuddy AI 的安装位置，并在导入日志中显示检测到的客户端版本

```bat
rem 查看可选的历史备份
workbuddy-migrate restore --list

rem 恢复最近一次备份
workbuddy-migrate restore

rem 恢复指定的历史备份
workbuddy-migrate restore --backup-file "%USERPROFILE%\.workbuddy\auth\workbuddy-desktop.info.bak.20261229-160000"
```

#### 本地 OpenAI 兼容反向代理（给其他 AI 软件使用）

内置反代可以把你的 WorkBuddy 登录态转换为标准 OpenAI 协议，供 Cherry Studio、ChatBox、Open WebUI、Continue、Cline 等支持“自定义 OpenAI 端点”的软件使用。

> 原理：WorkBuddy 桌面端使用 `https://copilot.tencent.com/v2/chat/completions` 上游接口，只支持流式请求。本工具在本地启动一个 HTTP 服务，使用你的登录令牌代发请求；非流式客户端请求会由代理自动聚合 SSE 分片为标准 `chat.completion` 响应。
>
> 仅监听 `127.0.0.1`，请勿将端口暴露到公网。该功能依赖 WorkBuddy 当前上游接口，可能随客户端更新而变化；请遵守 WorkBuddy 用户协议，仅用于你自己的账号。

命令行启动：

```bat
rem 使用当前 WorkBuddy 登录（需要 at-rest 密钥解析登录令牌）
set WORKBUDDY_AT_REST_KEY=<at-rest 密钥 base64>
workbuddy-migrate proxy

rem 旧参数仍然兼容：等价于 --listen 127.0.0.1:8787
workbuddy-migrate proxy --port 8787

rem 使用账号库中保存的某个账号（账号库加密时附带主密码）
workbuddy-migrate proxy --account "主账号" --vault-password "<主密码>"

rem 在账号库全部已保存账号之间按请求轮询（加密账号库会自动解密到内存）
workbuddy-migrate proxy --rotate --vault-password "<主密码>"

rem 可选：要求客户端携带本地 API Key，并把未知模型名映射到指定默认模型
workbuddy-migrate proxy --api-key "local-secret" --default-model deepseek-v4.1-flash

rem 查看更多反代选项
workbuddy-migrate proxy --help

rem 查看可用模型 ID（不需要登录）
workbuddy-migrate proxy --list-models
```

完整参数一览：

| 参数 | 默认值 | 说明 |
| --- | --- | --- |
| `--listen <host:port>` | `127.0.0.1:8787`（或环境变量 `WORKBUDDY_PROXY_LISTEN`） | 监听地址 |
| `--port` / `--host` | `8787` / `127.0.0.1` | 旧版参数，未指定 `--listen` 时生效 |
| `--upstream <url>` | `https://copilot.tencent.com`（或 `WORKBUDDY_PROXY_UPSTREAM`） | 上游地址；协议翻译接口会自动在其后追加 `/v2/chat/completions`，若填写以 `/chat/completions` 结尾的完整地址则直接使用 |
| `--account <id或备注>` | - | 使用指定已保存账号；与 `--rotate` 互斥 |
| `--rotate` | 关 | 在所有已保存账号之间轮询 |
| `--accounts-dir <dir>` | exe 同级 `workbuddy-accounts` | 账号库目录 |
| `--vault-password <pw>` | 环境变量 `WORKBUDDY_VAULT_PASSWORD`，否则尝试 DPAPI 自动解锁 | 加密账号库主密码 |
| `--config-dir <dir>` / `--kind workbuddy\|workbuddy-ai` | 默认配置目录 / `workbuddy` | 指定本机登录来源；`--config-dir` 不能与账号模式同时使用 |
| `--key <base64>` | 环境变量 `WORKBUDDY_AT_REST_KEY` | at-rest 解密密钥 |
| `--api-key <key>` | 无（或 `WORKBUDDY_PROXY_API_KEY`） | 本地访问密钥；客户端可用 `Authorization: Bearer`、`x-api-key`、`api-key` 或自定义头+前缀提交 |
| `--api-key-header` / `--api-key-prefix` | `Authorization` / `Bearer ` | 自定义本地密钥的请求头与前缀 |
| `--profile workbuddy\|generic` | `workbuddy` | 请求头配置档：`workbuddy` 附带官方客户端风格请求头，`generic` 只注入鉴权头（及可选 `X-User-Id`） |
| `--region cn\|global` | `cn` | 影响默认 Origin/Referer 与域名请求头 |
| `--auth-header` / `--auth-prefix` | `Authorization` / `Bearer ` | 上游接收访问令牌的请求头与前缀 |
| `--header "Name: Value"` | - | 追加/覆盖上游请求头，可重复；优先级最高 |
| `--timeout <秒>` | `900` | 上游响应读取超时 |
| `--connect-timeout <秒>` | `15` | 上游连接超时 |
| `--max-body-mb <MiB>` | `64` | 请求体上限，超限返回 413 |
| `--no-cors` | 关 | 关闭 CORS 响应头与 OPTIONS 预检；默认开启 |
| `--verbose` | 关 | 每个请求打印一行日志 |
| `--default-model <id>` | `deepseek-v4.1-flash` | 未知模型名回退到的模型 |
| `--list-models` | - | 只打印模型列表后退出 |

凭据来源与自动刷新：

- **无需保持 WorkBuddy 桌面端运行**：访问令牌临近过期（提前 5 分钟）或上游返回 401 时，反代直接调用 WorkBuddy 令牌刷新接口（`POST https://<auth.domain>/v2/plugin/auth/token/refresh`），获取新的 Access Token / Refresh Token 并重试请求
- **本机登录**（默认）：每次请求前检查本机登录文件（`mtime`/大小），WorkBuddy 刷新令牌后自动重新解密；反代自行刷新后，会把新令牌用当前 at-rest 密钥重新加密并原子写回登录文件（写回前检测文件是否被 WorkBuddy 同时修改，避免覆盖更新的令牌），因此不会破坏桌面端登录状态
- **单个账号 / 轮询**：明文账号库同样读取账号登录文件并支持自动刷新写回；加密账号库解锁后在内存中刷新令牌，并把刷新后的令牌重新加密写回账号库（同步更新账号索引中的过期时间），重启后仍然有效
- **并发与失败保护**：同一时刻只执行一次刷新；刷新失败后 15 秒内不会重复请求刷新接口；刷新后的令牌不会出现在日志、状态接口或客户端响应中
- **上游 401 重试**：先检查登录文件是否已被外部刷新，再自动刷新令牌重试；轮询模式下会依次尝试下一个账号（最多 3 个账号，否则最多 2 次）
- 若没有 Refresh Token 或 Refresh Token 已过期/失效，反代会给出重新登录 WorkBuddy 的提示；透传响应的 401 会带 `X-WorkBuddy-Proxy-Notice` 头，翻译接口会在错误信息中附带提示

协议与接口：

| 方法与路径 | 说明 |
| --- | --- |
| `GET /v1/models`、`GET /models` | 列出当前 WorkBuddy 产品配置中启用的模型（从 `~/.workbuddy/product-snapshots` 读取，失败时使用内置列表） |
| `GET /v1/models/<id>` | 查询单个模型 |
| `POST /v1/chat/completions` | OpenAI Chat Completions；`stream: true/false`、`tools`、多模态内容等字段转发上游 |
| `POST /v1/messages`（及 `/messages`） | Anthropic Messages API；支持 `system`、`tools` / `tool_choice`、`tool_use` / `tool_result`、图片、`thinking`、流式 SSE 与 `stream: false` 聚合，错误使用 Anthropic 格式 |
| `GET /__workbuddy/health` | 免鉴权健康检查（`status`/`service`/`version`/`protocols`） |
| `GET /__workbuddy/status` | 运行状态：监听地址、上游、配置档、区域、轮询开关、账号摘要（`label`/`uid`/`keyId`/`expiresAt`/`accessExpired`/`refreshable`/`refreshExpiresAt`/`refreshExpired`/`loadedAt`，不含令牌）、请求计数；启用本地 API Key 时需鉴权 |
| `GET /`、`GET /health`、`GET /v1` | 反代信息、OpenAI/Anthropic Base URL 与端点 |
| 其他任意方法/路径（如 `/v2/...`） | 原样透传到上游：注入 WorkBuddy 登录令牌与官方风格请求头，回传上游状态码、响应头和流式响应体 |

其他 AI 软件填写方式：

| 软件类型 | Base URL | API Key | 说明 |
| --- | --- | --- | --- |
| OpenAI 兼容 | `http://127.0.0.1:8787/v1` | 启动时设置的本地 API Key（未设置可填任意非空值） | 聊天补全走 `/v1/chat/completions` |
| Anthropic 兼容（Claude Code、Cline、Roo Code、Cherry Studio 等） | `http://127.0.0.1:8787` | 同上（同时支持 `x-api-key` 头） | 客户端会自动请求 `/v1/messages`；如软件要求 `/v1` 结尾，填 `http://127.0.0.1:8787` 后确认实际请求路径为 `/v1/messages` |

说明：

- 上游只接受流式，翻译接口始终以 `stream=true` 请求上游；客户端要求非流式时自动聚合正文、`reasoning_content`、工具调用参数和 `usage`（Anthropic 响应会转换回 `content` 块、`stop_reason` 与 `usage`）
- 未知模型名（如客户端硬编码的 `gpt-4o`、`claude-sonnet-4-*`）会映射到 `--default-model`（默认 `deepseek-v4.1-flash`）；请求中指定的 `model` 仍会保留在响应里
- 若上游返回 401，反代会先检查外部更新的凭据，再自动刷新令牌后重试（轮询模式下继续切换下一个账号）；若仍失败，通常表示 Refresh Token 已失效或已被其他端轮换，请重新登录一次 WorkBuddy 或重新导出账号
- 默认只监听 `127.0.0.1`；如果监听非回环地址且未设置 `--api-key`，启动时会打印安全警告
- 本地 API Key 只用于校验访问反代的客户端，不会被转发到上游；`/__workbuddy/status` 与日志不会泄漏令牌或本地密钥
- 透传模式适合继续使用 WorkBuddy 原生 `/v2/...` 接口；翻译模式适合把 WorkBuddy 模型接入其他 AI 软件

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

#### v0.4 界面功能一览

- **账号库主密码（保险库）**：可设置/修改/关闭主密码，启动时使用主密码解锁；Windows 下可勾选“用 Windows DPAPI 记住密钥”自动解锁；忘记主密码且无 DPAPI 时账号库无法恢复
- **加密账号库打包**：在界面中把整个账号库导出为带密码的 `.wbpk` 文件，或从打包文件导入到当前账号库（同名账号覆盖）
- **导入旧备份**：把旧版 `workbuddy-login-backup\` 目录（或其中的 `workbuddy-desktop.info` 文件）直接导入为账号
- **历史备份与回滚**：列出登录文件的 `.bak` / `.bak.<UTC时间戳>` 历史版本，可一键恢复任意版本
- **解密并打开（关闭后自动删除）**：把选中账号解密到临时目录并打开文件夹/JSON，关闭后自动安全删除临时明文；操作前显示风险提示
- **安全清理**：删除账号时安全覆写后删除凭据文件；关闭加密保险库时可一并清理明文残留
- **令牌过期提醒**：账号列表与状态栏显示令牌有效期状态，打开界面或启动反代时提示已过期的账号
- **主题与语言**：主题支持跟随系统 / 浅色 / 深色；界面支持中文 / English 切换
- **托盘常驻与快捷键**：关闭窗口默认最小化到托盘；托盘菜单可快速切换账号；全局快捷键 `Ctrl+Alt+W` 显示/隐藏窗口；单实例运行（重复启动会激活已有窗口）
- **完整本地反代面板**：监听主机/端口、上游地址、请求头配置档（WorkBuddy / Generic）、区域（CN / Global）、轮询全部已保存账号、本地 API Key、默认模型、CORS、请求日志、高级选项（上游鉴权头/前缀、额外请求头、读取/连接超时、请求体上限）；一键复制 OpenAI Base URL 与 Anthropic Base，随时刷新 `/__workbuddy/status` 查看账号与请求统计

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
3. 在 `dist\` 下汇总 `workbuddy-migrate.exe`、`workbuddy-gui.exe`、批处理脚本、`start-gui.cmd`、回退 GUI 脚本、README、LICENSE、CHANGELOG、SECURITY、CONTRIBUTING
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
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\publish.ps1 -Tag v0.5.0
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
