# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.5.0] - 2026-12-30

### Added

- **Proxy self-refresh without the WorkBuddy desktop app**: when the access token is
  close to expiry (5 minutes) or the upstream returns 401, the proxy calls the
  WorkBuddy token refresh endpoint itself, retries the request with the new token,
  and keeps working even when WorkBuddy is not running.
- Refreshed tokens for the local login file are re-encrypted with the at-rest key
  and written back atomically; the proxy detects concurrent file changes made by
  WorkBuddy so it never overwrites a newer token.
- Refreshed tokens for encrypted-vault accounts are written back into the encrypted
  account store (and account expiry metadata is updated), so they survive restarts.
- Single-flight refresh locking and a 15-second failure cooldown prevent concurrent
  requests from rotating the same refresh token repeatedly.
- `refreshable`, `refreshExpiresAt` and `refreshExpired` fields in
  `/__workbuddy/status` account summaries (refresh tokens are never exposed).
- Clear guidance when refresh is impossible: pass-through 401 responses include
  `X-WorkBuddy-Proxy-Notice`, and OpenAI/Anthropic translation errors suggest signing
  in to WorkBuddy again.

### Changed

- Encrypted-vault credentials are refreshed in memory and persisted back to the
  encrypted store instead of being treated as read-only.
- README and SECURITY documentation updated for proxy-managed token refresh.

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
