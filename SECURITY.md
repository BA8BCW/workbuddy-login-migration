# Security Policy

## Supported versions

| Version | Supported |
| --- | --- |
| 0.5.x | Yes |
| 0.4.x and earlier | No (please upgrade) |

## Reporting a vulnerability

Please **do not** open a public issue for security problems.

- Use GitHub's private vulnerability reporting on this repository
  (Security → Report a vulnerability), or contact the maintainer privately.
- Include the affected version, reproduction steps, and impact. Do not attach real
  login credentials, access tokens, refresh tokens, or account backup files.
- You can expect an initial acknowledgement within a few days. Please allow time for a
  fix before public disclosure.

## Security model and data handling

- **Login credentials are sensitive.** `workbuddy-login-backup/`, `workbuddy-accounts/`,
  `*.bak`, decrypted JSON files and logs must never be committed or shared. They are
  ignored by `.gitignore` by default.
- **At-rest key**: the WorkBuddy credential file is encrypted with AES-256-GCM using a
  key derived from the user's at-rest key. The at-rest key is supplied via `--key` or
  `WORKBUDDY_AT_REST_KEY` and is not written to disk by this tool.
- **Account vault**: when master-password protection is enabled, the account index and
  credential blobs are encrypted with AES-256-GCM using a key derived by PBKDF2-SHA256.
  On Windows the vault key may be sealed with DPAPI for automatic unlock for the same
  Windows user. The master password itself is never stored.
- **Temporary plaintext**: encrypted accounts are materialized into a temporary directory
  only for the duration of an operation and are securely removed afterwards. Decrypted
  output from `decrypt --out` is restricted to the current user with `icacls`.
- **Local proxy**:
  - Listens on `127.0.0.1:8787` by default. Binding to a non-loopback address exposes
    the ability to use your account to anyone who can reach the port — always set
    `--api-key` in that case.
  - Tokens and local API keys are never logged, returned by `/__workbuddy/status`, or
    forwarded to upstream as client credentials.
  - The proxy refreshes tokens itself when needed. For local login files it detects
    concurrent external changes and writes the refreshed token pair back atomically,
    re-encrypted with the existing at-rest key. For encrypted vault accounts the
    refreshed credentials are written back to the encrypted account store. Refresh
    tokens are never sent to clients or written to logs.
- **Releases**: verify `SHA256SUMS.txt` from the release page before running binaries.

## Scope

The following are out of scope: issues requiring a compromised local machine or
malware with the same user privileges, vulnerabilities in WorkBuddy itself or its
servers, and user-shared backups that already contain plaintext credentials.
