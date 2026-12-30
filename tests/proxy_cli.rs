// SPDX-License-Identifier: GPL-3.0-or-later
// Smoke test for the `workbuddy-migrate proxy` command line entry point.

use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};

use workbuddy_migrate::{build_aad, parse_at_rest_key, AUTH_REL};

const KEY_B64: &str = "Sik9U5aXhCdwTVEwsEySDOmDoB9r9ntFxHF1fst9LQI=";

fn encrypt_field(key: &[u8; 32], kid: &str, plaintext: &str) -> Value {
    let cipher = Aes256Gcm::new_from_slice(key).unwrap();
    let nonce_bytes = [3u8; 12];
    let aad = build_aad(kid, 1, false);
    let mut ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext.as_bytes(),
                aad: &aad,
            },
        )
        .unwrap();
    let tag = ciphertext.split_off(ciphertext.len() - 16);
    let envelope = json!({
        "suite": 1,
        "keyId": kid,
        "nonce": STANDARD.encode(nonce_bytes),
        "authTag": STANDARD.encode(tag),
        "ciphertext": STANDARD.encode(ciphertext),
    });
    json!({
        "$wbEncrypted": 1,
        "envelope": STANDARD.encode(serde_json::to_vec(&envelope).unwrap())
    })
}

fn write_auth_file(path: &Path) {
    let (key, kid) = parse_at_rest_key(KEY_B64).unwrap();
    let exp = (workbuddy_migrate::now_ms() as u64) + 3_600_000;
    let value = json!({
        "account": { "uid": "uid-cli", "nickname": "cli-tester" },
        "auth": {
            "accessToken": encrypt_field(&key, &kid, "CLI_ACCESS_TOKEN"),
            "refreshToken": encrypt_field(&key, &kid, "CLI_REFRESH_TOKEN"),
            "expiresAt": exp,
            "refreshExpiresAt": exp + 86_400_000u64,
        }
    });
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn get(url: &str, api_key: Option<&str>) -> (u16, String) {
    let agent = ureq::AgentBuilder::new().build();
    let mut req = agent.get(url);
    if let Some(key) = api_key {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }
    match req.call() {
        Ok(resp) => (resp.status(), resp.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, resp)) => (code, resp.into_string().unwrap_or_default()),
        Err(err) => panic!("transport error: {err}"),
    }
}

#[test]
fn proxy_cli_serves_health_and_status() {
    let dir = std::env::temp_dir().join(format!(
        "wb-proxy-cli-{}-{}",
        std::process::id(),
        workbuddy_migrate::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    write_auth_file(&dir.join(AUTH_REL));

    // Pick a free local port, then let the CLI bind it.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let listen = format!("127.0.0.1:{port}");
    let base = format!("http://{listen}");

    let child = Command::new(env!("CARGO_BIN_EXE_workbuddy-migrate"))
        .args([
            "proxy",
            "--listen",
            &listen,
            "--config-dir",
            dir.to_str().unwrap(),
            "--key",
            KEY_B64,
            "--api-key",
            "cli-secret",
            "--upstream",
            "http://127.0.0.1:9",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn workbuddy-migrate proxy");
    let _guard = ChildGuard(child);

    // Wait for the listener to come up.
    let deadline = Instant::now() + Duration::from_secs(20);
    let health_url = format!("{base}/__workbuddy/health");
    loop {
        match ureq::get(&health_url).call() {
            Ok(_) => break,
            Err(err) => {
                if Instant::now() >= deadline {
                    panic!("proxy did not start listening: {err}");
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }

    let (status, body) = get(&health_url, None);
    assert_eq!(status, 200);
    assert!(body.contains("workbuddy-proxy"));

    let status_url = format!("{base}/__workbuddy/status");
    let (status, _) = get(&status_url, None);
    assert_eq!(status, 401);
    let (status, _) = get(&status_url, Some("wrong"));
    assert_eq!(status, 401);

    let (status, body) = get(&status_url, Some("cli-secret"));
    assert_eq!(status, 200, "body: {body}");
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["status"], "ok");
    assert_eq!(parsed["listen"], listen);
    assert_eq!(parsed["upstream"], "http://127.0.0.1:9");
    assert_eq!(parsed["apiKeyRequired"], true);
    assert_eq!(parsed["accounts"][0]["uid"], "uid-cli");
    assert_eq!(parsed["accounts"][0]["accessExpired"], false);
    // No token or local key may leak through the status endpoint.
    assert!(!body.contains("CLI_ACCESS_TOKEN"));
    assert!(!body.contains("cli-secret"));

    drop(_guard);
    let _ = fs::remove_dir_all(&dir);
}
