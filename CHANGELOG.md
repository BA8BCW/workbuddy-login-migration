# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.4.0] - 2026-12-30

### Added

- **Encrypted multi-account vault**: optional master password (AES-256-GCM + PBKDF2-SHA256),
  automatic unlock on Windows via DPAPI, and changing/removing the master password.
- **Portable encrypted account packs** (`WBPK1`) with import/export, plus importing old
  backup folders or auth files directly as accounts.
- **Atomic writes and backup history**: installs and credential writes use atomic replace;
  the previous login file is kept as `.bak` plus timestamped `.bak.<UTC>` history (latest
  10 kept), and any historical backup can be restored from the CLI or GUI.
- **Automatic WorkBuddy discovery** (install path + version) and key-id compatibility
  diagnostics in `verify` (including `--json` machine-readable output).
- **Native GUI (`workbuddy-gui.exe`)**: vault setup/unlock/pack import-export, old backup
  import, backup history restore, "decrypt & open (auto-delete on close)" with risk
  warning, theme (system/light/dark), Chinese/English switch, token-expiry warnings,
  minimize to tray, tray account switching, single-instance guard, global hotkey
  `Ctrl+Alt+W`, and a full local proxy control panel.
- **Local reverse proxy** with two modes in one service:
  - Standard protocol endpoints for other AI software: OpenAI-compatible
    `GET /v1/models`, `POST /v1/chat/completions` and Anthropic `POST /v1/messages`
    (tool calls, images, streaming SSE, non-stream aggregation from upstream SSE).
  - Pass-through mode for any other path (e.g. `/v2/...`) with WorkBuddy token injection.
  - Credential sources: local login file (auto-reload on change and on upstream 401),
    one saved account, or round-robin rotation across all saved accounts.
  - Header profile `workbuddy` / `generic`, region `cn` / `global`, configurable upstream
    auth header/prefix, extra headers, connect/read timeouts, request body limit, CORS,
    verbose request logging.
  - Local API key (`Authorization: Bearer`, `x-api-key`, `api-key`), control endpoints
    `/__workbuddy/health` and `/__workbuddy/status` (never exposes tokens or keys).
- **Integration tests** for proxy pass-through, token injection, API-key protection,
  401 retry/credential reload, account rotation, body limits/CORS, protocol translation
  tests, and a CLI smoke test.
- Windows executable version resources and icon (`build.rs`, `assets/workbuddy.ico`).
- Documentation: `CHANGELOG.md`, `SECURITY.md`, `CONTRIBUTING.md`.

### Changed

- Account operations (`remove`, `rename`, `clear`, vault changes) now go through the
  encrypted store and securely overwrite removed credential files.
- `decrypt --out` restricts output file permissions with `icacls`.
- Release packaging now includes the changelog, security and contributing documents.

### Security

- Removed credentials are overwritten before deletion; temporary decrypted copies made
  for installing/server use are deleted automatically.
- Proxy defaults to loopback only; binding a non-loopback address without `--api-key`
  prints a warning.

## [0.3.0] - 2026-12-29

### Added

- Multi-account store (`workbuddy-accounts/`) with export/list/install/rename/remove.
- Native Rust GUI executable (`workbuddy-gui.exe`) based on `eframe`/`egui`.
- Initial local reverse proxy with token injection and OpenAI-compatible endpoint.

## [0.2.0] - 2026-12-28

### Added

- Rust migration engine (`workbuddy-migrate`) with export/install/restore/verify/decrypt.
- Windows batch script menu and PowerShell fallback GUI.

## [0.1.0] - 2026-12-27

### Added

- Initial WorkBuddy login credential export/import batch tool.
