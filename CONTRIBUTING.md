# Contributing

Thanks for considering a contribution! This project is licensed under
GPL-3.0-or-later.

## Development setup

Requirements:

- Rust stable (see <https://rustup.rs/>)
- Windows (the GUI, DPAPI vault and tray features are Windows-specific)
- PowerShell 5.1+ for the release/install scripts

Useful commands:

```powershell
cargo check --lib --bins
cargo test
cargo build --release
```

Release build and package:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

## Project layout

- `src/lib.rs`: encryption/envelope parsing, backup/restore, install, discovery.
- `src/accounts.rs`: multi-account store, encrypted vault, DPAPI, sealed packs.
- `src/proxy.rs`: local reverse proxy (OpenAI/Anthropic translation + pass-through).
- `src/main.rs`: CLI (`workbuddy-migrate`).
- `src/bin/gui.rs`: native GUI (`workbuddy-gui`).
- `tests/`: integration and CLI smoke tests for the proxy.
- `scripts/`: build, install and publish scripts.
- `migrate-workbuddy-login.bat`: zero-dependency batch menu (must stay GBK + CRLF).

## Guidelines

- Keep changes focused and consistent with the existing code style.
- New source files must include the SPDX header:
  `// SPDX-License-Identifier: GPL-3.0-or-later` and the copyright line.
- `migrate-workbuddy-login.bat` **must** be encoded as GBK with CRLF line endings.
  PowerShell scripts **must** be UTF-8 with BOM (for Windows PowerShell 5.1).
- Never commit real credentials, `workbuddy-login-backup/`, `workbuddy-accounts/`,
  `dist/`, zip archives or decrypted JSON. Use synthetic test keys/fixtures.
- Run `cargo test` (and `cargo check --lib --bins`) before opening a pull request.
- Do not add dependencies that significantly increase binary size or require a runtime
  for the GUI/CLI without discussion.
- GUI text should use the `t(zh, en)` helper so Chinese and English stay in sync.
- Describe user-visible changes in `CHANGELOG.md` under an "Unreleased" or new version
  heading.

## Submitting changes

1. Fork the repository and create a feature branch.
2. Make your changes with tests where practical.
3. Ensure `cargo test` passes and the working tree contains no secrets.
4. Open a pull request describing the motivation, behavior changes and verification.
