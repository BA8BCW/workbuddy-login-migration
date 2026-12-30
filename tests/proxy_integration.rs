// SPDX-License-Identifier: GPL-3.0-or-later
// End-to-end tests for the local authenticated reverse proxy.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use tiny_http::{Header, Response, Server, StatusCode};

use workbuddy_migrate::proxy::{
    resolve_proxy_targets, ProxyAuthTarget, ProxyConfig, ProxyCredentialSource, ProxyProfile,
    ProxyRegion, RunningProxy,
};
use workbuddy_migrate::{build_aad, parse_at_rest_key, AUTH_REL};

const KEY_B64: &str = "Sik9U5aXhCdwTVEwsEySDOmDoB9r9ntFxHF1fst9LQI=";
const TOKEN_A: &str = "ACCESS_TOKEN_A";
const TOKEN_B: &str = "ACCESS_TOKEN_B";

fn encrypt_field(key: &[u8; 32], kid: &str, plaintext: &str) -> Value {
    let cipher = Aes256Gcm::new_from_slice(key).unwrap();
    let nonce_bytes = [7u8; 12];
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
    let envelope_text = STANDARD.encode(serde_json::to_vec(&envelope).unwrap());
    json!({ "$wbEncrypted": 1, "envelope": envelope_text })
}

fn auth_json(token: &str, uid: &str) -> Value {
    let (key, kid) = parse_at_rest_key(KEY_B64).unwrap();
    let exp = (workbuddy_migrate::now_ms() as u64) + 3_600_000;
    json!({
        "account": {
            "uid": uid,
            "nickname": "tester"
        },
        "auth": {
            "accessToken": encrypt_field(&key, &kid, token),
            "refreshToken": encrypt_field(&key, &kid, "REFRESH_TOKEN"),
            "expiresAt": exp,
            "refreshExpiresAt": exp + 86_400_000u64,
        }
    })
}

fn write_auth_file(path: &Path, token: &str) {
    write_auth_file_for(path, token, "uid-test");
}

fn write_auth_file_for(path: &Path, token: &str, uid: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(
        path,
        serde_json::to_string_pretty(&auth_json(token, uid)).unwrap(),
    )
    .unwrap();
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wb-proxy-test-{tag}-{}-{}",
        std::process::id(),
        workbuddy_migrate::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Debug, Clone)]
struct SeenRequest {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl SeenRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

struct MockUpstream {
    base_url: String,
    seen: Arc<Mutex<Vec<SeenRequest>>>,
    /// When set, `/v2/retry` rewrites this auth file to TOKEN_B before
    /// rejecting the stale token, simulating the desktop app refreshing it.
    refresh_auth: Arc<Mutex<Option<PathBuf>>>,
}

fn spawn_mock_upstream() -> MockUpstream {
    let server = Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let seen: Arc<Mutex<Vec<SeenRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_for_thread = Arc::clone(&seen);
    let refresh_auth: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    let refresh_for_thread = Arc::clone(&refresh_auth);

    thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let method = request.method().as_str().to_string();
            let url = request.url().to_string();
            let mut headers = Vec::new();
            for header in request.headers() {
                headers.push((
                    header.field.as_str().as_str().to_string(),
                    header.value.as_str().to_string(),
                ));
            }
            let mut body = Vec::new();
            let _ = request.as_reader().read_to_end(&mut body);
            let body = String::from_utf8_lossy(&body).to_string();
            let auth = headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            seen_for_thread.lock().unwrap().push(SeenRequest {
                method,
                url: url.clone(),
                headers,
                body: body.clone(),
            });

            let path_only = url.split('?').next().unwrap_or(url.as_str());
            if path_only == "/v2/retry" && auth != format!("Bearer {TOKEN_B}") {
                if let Some(path) = refresh_for_thread.lock().unwrap().clone() {
                    write_auth_file(&path, TOKEN_B);
                }
                let resp = Response::from_string(r#"{"error":"token expired"}"#)
                    .with_status_code(StatusCode(401))
                    .with_header(
                        Header::from_bytes("Content-Type", "application/json").unwrap(),
                    );
                let _ = request.respond(resp);
                continue;
            }
            if path_only == "/v2/stream" {
                let data = b"data: one\n\ndata: two\n\ndata: [DONE]\n\n".to_vec();
                let resp = Response::new(
                    StatusCode(200),
                    vec![Header::from_bytes("Content-Type", "text/event-stream").unwrap()],
                    Cursor::new(data),
                    None,
                    None,
                );
                let _ = request.respond(resp);
                continue;
            }
            if path_only == "/v2/chat/completions" {
                let sse = concat!(
                    "data: {\"id\":\"cmb-1\",\"model\":\"deepseek-v4.1-flash\",\"created\":5,\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"你好\"},\"finish_reason\":\"\"}]}\n\n",
                    "data: {\"id\":\"cmb-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"，世界\"},\"finish_reason\":\"\"}]}\n\n",
                    "data: {\"id\":\"cmb-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":4,\"total_tokens\":12}}\n\n",
                    "data: [DONE]\n\n"
                );
                let resp = Response::new(
                    StatusCode(200),
                    vec![Header::from_bytes("Content-Type", "text/event-stream").unwrap()],
                    Cursor::new(sse.as_bytes().to_vec()),
                    None,
                    None,
                );
                let _ = request.respond(resp);
                continue;
            }
            if path_only == "/v2/unauthorized" {
                let resp = Response::from_string(r#"{"error":"forbidden"}"#)
                    .with_status_code(StatusCode(403))
                    .with_header(
                        Header::from_bytes("Content-Type", "application/json").unwrap(),
                    );
                let _ = request.respond(resp);
                continue;
            }
            let payload = json!({
                "ok": true,
                "method": request.method().as_str(),
                "path": url,
                "authorization": auth,
                "body": body,
            });
            let resp = Response::from_string(payload.to_string()).with_header(
                Header::from_bytes("Content-Type", "application/json").unwrap(),
            );
            let _ = request.respond(resp);
        }
    });

    MockUpstream {
        base_url: format!("http://{addr}"),
        seen,
        refresh_auth,
    }
}

fn base_config(upstream: &str, target: ProxyAuthTarget) -> ProxyConfig {
    ProxyConfig {
        listen: "127.0.0.1:0".to_string(),
        upstream: upstream.to_string(),
        key: KEY_B64.to_string(),
        targets: vec![target],
        rotate: false,
        profile: ProxyProfile::WorkBuddy,
        region: ProxyRegion::Cn,
        ..ProxyConfig::default()
    }
}

fn call(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (u16, String) {
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let mut req = agent.request(method, url);
    for (name, value) in headers {
        req = req.set(name, value);
    }
    let result = match body {
        Some(body) => req.send_string(body),
        None => req.call(),
    };
    match result {
        Ok(resp) => (resp.status(), resp.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, resp)) => {
            (code, resp.into_string().unwrap_or_default())
        }
        Err(err) => panic!("transport error: {err}"),
    }
}

#[test]
fn injects_workbuddy_credentials_and_headers() {
    let dir = temp_dir("inject");
    let auth_path = dir.join(AUTH_REL);
    write_auth_file(&auth_path, TOKEN_A);
    let mock = spawn_mock_upstream();

    let proxy = RunningProxy::start(base_config(
        &mock.base_url,
        ProxyAuthTarget {
            label: "test".to_string(),
            auth_path: auth_path.clone(),
        },
    ))
    .unwrap();
    let base = proxy.base_url();

    // GET with query string and a custom client header.
    let (status, body) = call(
        "GET",
        &format!("{base}/v2/echo?x=1&y=2"),
        &[("X-Custom", "abc"), ("X-Api-Key", "should-not-leak")],
        None,
    );
    assert_eq!(status, 200, "body: {body}");
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["ok"], true);

    // POST with JSON body is forwarded verbatim.
    let (status, body) = call(
        "POST",
        &format!("{base}/v2/enterprises/personal/models"),
        &[("Content-Type", "application/json")],
        Some(r#"{"hello":"world"}"#),
    );
    assert_eq!(status, 200, "body: {body}");

    // Upstream error statuses are relayed, not turned into 502.
    let (status, body) = call("GET", &format!("{base}/v2/unauthorized"), &[], None);
    assert_eq!(status, 403, "body: {body}");
    assert!(body.contains("forbidden"));

    // SSE / chunked body is relayed with content type intact.
    let (status, body) = call("GET", &format!("{base}/v2/stream"), &[], None);
    assert_eq!(status, 200);
    assert_eq!(body, "data: one\n\ndata: two\n\ndata: [DONE]\n\n");

    // Chat path gets the extra session / attribution headers.
    let (status, _) = call(
        "POST",
        &format!("{base}/v2/chat/completions"),
        &[("Content-Type", "application/json"), ("Accept", "text/event-stream")],
        Some(r#"{"stream":true}"#),
    );
    assert_eq!(status, 200);

    let seen = mock.seen.lock().unwrap();
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].url, "/v2/echo?x=1&y=2");
    assert_eq!(
        seen[0].header("authorization"),
        Some("Bearer ACCESS_TOKEN_A")
    );
    assert_eq!(seen[0].header("x-user-id"), Some("uid-test"));
    assert_eq!(seen[0].header("x-codebuddy-request"), Some("1"));
    assert_eq!(seen[0].header("x-requested-with"), Some("XMLHttpRequest"));
    assert_eq!(seen[0].header("origin"), Some("https://www.codebuddy.cn"));
    assert_eq!(seen[0].header("referer"), Some("https://www.codebuddy.cn/"));
    assert!(seen[0]
        .header("user-agent")
        .unwrap_or("")
        .starts_with("WorkBuddy/5.5.4"));
    assert_eq!(seen[0].header("x-custom"), Some("abc"));
    assert!(seen[0].header("x-api-key").is_none());

    assert_eq!(seen[1].method, "POST");
    assert_eq!(seen[1].body, r#"{"hello":"world"}"#);
    assert_eq!(seen[1].header("content-type"), Some("application/json"));
    assert_eq!(seen[1].header("authorization"), Some("Bearer ACCESS_TOKEN_A"));

    let chat = &seen[4];
    assert_eq!(chat.url, "/v2/chat/completions");
    assert_eq!(chat.header("x-agent-purpose"), Some("conversation"));
    assert_eq!(chat.header("x-ide-name"), Some("WorkBuddy"));
    assert_eq!(chat.header("x-conversation-request-id").map(|s| s.len()), Some(32));
    assert_eq!(chat.header("x-conversation-id").map(|s| s.len()), Some(32));
    assert_eq!(chat.header("x-b3-spanid").map(|s| s.len()), Some(16));
    assert_eq!(chat.header("accept"), Some("text/event-stream"));
}

#[test]
fn local_api_key_protects_proxy_and_status() {
    let dir = temp_dir("apikey");
    let auth_path = dir.join(AUTH_REL);
    write_auth_file(&auth_path, TOKEN_A);
    let mock = spawn_mock_upstream();

    let mut cfg = base_config(
        &mock.base_url,
        ProxyAuthTarget {
            label: "test".to_string(),
            auth_path,
        },
    );
    cfg.api_key = Some("local-secret".to_string());
    let proxy = RunningProxy::start(cfg).unwrap();
    let base = proxy.base_url();

    // Health endpoint stays open.
    let (status, body) = call("GET", &format!("{base}/__workbuddy/health"), &[], None);
    assert_eq!(status, 200);
    assert!(body.contains("workbuddy-proxy"));

    // Missing / wrong local key is rejected and never reaches upstream.
    let (status, body) = call("GET", &format!("{base}/v2/echo"), &[], None);
    assert_eq!(status, 401);
    assert!(body.contains("workbuddy_proxy_error"));
    let (status, _) = call(
        "GET",
        &format!("{base}/v2/echo"),
        &[("Authorization", "Bearer wrong")],
        None,
    );
    assert_eq!(status, 401);
    assert!(mock.seen.lock().unwrap().is_empty());

    // Correct local key (Authorization: Bearer or x-api-key) reaches upstream;
    // upstream must see the WorkBuddy token, never the local key.
    let (status, _) = call(
        "GET",
        &format!("{base}/v2/echo"),
        &[("Authorization", "Bearer local-secret")],
        None,
    );
    assert_eq!(status, 200);
    let (status, _) = call(
        "GET",
        &format!("{base}/v2/echo"),
        &[("x-api-key", "local-secret")],
        None,
    );
    assert_eq!(status, 200);
    {
        let seen = mock.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        for req in seen.iter() {
            assert_eq!(req.header("authorization"), Some("Bearer ACCESS_TOKEN_A"));
            for (name, value) in &req.headers {
                assert!(
                    !value.contains("local-secret"),
                    "local proxy key leaked in upstream header {name}"
                );
            }
        }
    }

    // Status endpoint requires the local key and reports non-secret metadata.
    let (status, _) = call("GET", &format!("{base}/__workbuddy/status"), &[], None);
    assert_eq!(status, 401);
    let (status, body) = call(
        "GET",
        &format!("{base}/__workbuddy/status"),
        &[("Authorization", "Bearer local-secret")],
        None,
    );
    assert_eq!(status, 200, "body: {body}");
    let status_json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status_json["status"], "ok");
    assert_eq!(status_json["apiKeyRequired"], true);
    assert_eq!(status_json["accounts"][0]["label"], "test");
    assert_eq!(status_json["accounts"][0]["uid"], "uid-test");
    assert_eq!(status_json["accounts"][0]["accessExpired"], false);
    assert_eq!(status_json["requests"]["forwarded"], 2);
    assert!(!body.contains(TOKEN_A), "status endpoint must not expose tokens");
    assert!(!body.contains("local-secret"));
}

#[test]
fn reloads_credential_and_retries_once_on_401() {
    let dir = temp_dir("retry");
    let auth_path = dir.join(AUTH_REL);
    write_auth_file(&auth_path, TOKEN_A);
    let mock = spawn_mock_upstream();

    let proxy = RunningProxy::start(base_config(
        &mock.base_url,
        ProxyAuthTarget {
            label: "test".to_string(),
            auth_path: auth_path.clone(),
        },
    ))
    .unwrap();
    let base = proxy.base_url();

    // The proxy cached TOKEN_A at startup. The mock upstream rejects it once
    // (401), simulating an expired token, and rewrites the auth file with
    // TOKEN_B as if the WorkBuddy desktop app had refreshed it in the meantime.
    *mock.refresh_auth.lock().unwrap() = Some(auth_path.clone());

    let (status, body) = call("GET", &format!("{base}/v2/retry"), &[], None);
    assert_eq!(status, 200, "body: {body}");
    {
        let seen = mock.seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "expected one retry");
        assert_eq!(
            seen[0].header("authorization"),
            Some("Bearer ACCESS_TOKEN_A")
        );
        assert_eq!(
            seen[1].header("authorization"),
            Some("Bearer ACCESS_TOKEN_B")
        );
    }

    // A fresh request now uses TOKEN_B from cache/file without another retry.
    let (status, _) = call("GET", &format!("{base}/v2/echo"), &[], None);
    assert_eq!(status, 200);
    let (_, body) = call("GET", &format!("{base}/__workbuddy/status"), &[], None);
    let status_json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status_json["requests"]["retries"], 1);
}

#[test]
fn rotates_all_saved_accounts_round_robin() {
    let dir = temp_dir("rotate");
    let accounts_dir = dir.join("accounts");
    fs::create_dir_all(&accounts_dir).unwrap();

    let mut entries = Vec::new();
    for (idx, (id, label, token)) in [
        ("alpha-1", "alpha", TOKEN_A),
        ("beta-2", "beta", TOKEN_B),
    ]
    .iter()
    .enumerate()
    {
        let acct_dir = accounts_dir.join(id);
        write_auth_file_for(&acct_dir.join(AUTH_REL), token, &format!("uid-{label}"));
        // Accounts are listed newest-first, so make the first entry the newest
        // to keep the expected round-robin order alpha, beta, alpha, beta.
        let meta = json!({
            "id": id,
            "label": label,
            "uid": format!("uid-{label}"),
            "exportedAt": 2000 - idx as u64 * 1000,
            "keyId": "c74aaf9df09104a5",
            "fieldCount": 2
        });
        fs::write(acct_dir.join("meta.json"), meta.to_string()).unwrap();
        entries.push(meta);
    }
    fs::write(
        accounts_dir.join("index.json"),
        json!({ "accounts": entries }).to_string(),
    )
    .unwrap();

    let resolved = resolve_proxy_targets(&ProxyCredentialSource::AllAccounts {
        accounts_dir: Some(accounts_dir),
    })
    .unwrap();
    assert_eq!(resolved.targets.len(), 2);
    assert!(resolved.rotate);

    let mock = spawn_mock_upstream();
    let mut cfg = base_config(&mock.base_url, resolved.targets[0].clone());
    cfg.targets = resolved.targets;
    cfg.rotate = true;
    let proxy = RunningProxy::start(cfg).unwrap();
    let base = proxy.base_url();

    for _ in 0..4 {
        let (status, _) = call("GET", &format!("{base}/v2/echo"), &[], None);
        assert_eq!(status, 200);
    }
    let seen = mock.seen.lock().unwrap();
    let tokens: Vec<_> = seen
        .iter()
        .map(|r| r.header("authorization").unwrap_or("").to_string())
        .collect();
    assert_eq!(
        tokens,
        vec![
            "Bearer ACCESS_TOKEN_A".to_string(),
            "Bearer ACCESS_TOKEN_B".to_string(),
            "Bearer ACCESS_TOKEN_A".to_string(),
            "Bearer ACCESS_TOKEN_B".to_string(),
        ]
    );
    assert_eq!(seen[0].header("x-user-id"), Some("uid-alpha"));
    assert_eq!(seen[1].header("x-user-id"), Some("uid-beta"));
}

#[test]
fn rejects_oversized_body_and_supports_cors_preflight() {
    let dir = temp_dir("limits");
    let auth_path = dir.join(AUTH_REL);
    write_auth_file(&auth_path, TOKEN_A);
    let mock = spawn_mock_upstream();

    let mut cfg = base_config(
        &mock.base_url,
        ProxyAuthTarget {
            label: "test".to_string(),
            auth_path,
        },
    );
    cfg.max_body_bytes = 32;
    let proxy = RunningProxy::start(cfg).unwrap();
    let base = proxy.base_url();

    let oversized = "x".repeat(64);
    let (status, body) = call(
        "POST",
        &format!("{base}/v2/echo"),
        &[("Content-Type", "application/json")],
        Some(oversized.as_str()),
    );
    assert_eq!(status, 413, "body: {body}");
    assert!(mock.seen.lock().unwrap().is_empty());

    // CORS preflight is answered locally.
    let (status, _) = call(
        "OPTIONS",
        &format!("{base}/v2/echo"),
        &[
            ("Origin", "http://localhost:3000"),
            ("Access-Control-Request-Method", "POST"),
        ],
        None,
    );
    assert_eq!(status, 204);
    assert!(mock.seen.lock().unwrap().is_empty());
}

#[test]
fn translates_openai_and_anthropic_with_mock_upstream() {
    let dir = temp_dir("translate");
    let auth_path = dir.join(AUTH_REL);
    write_auth_file(&auth_path, TOKEN_A);
    let mock = spawn_mock_upstream();

    let proxy = RunningProxy::start(base_config(
        &mock.base_url,
        ProxyAuthTarget {
            label: "test".to_string(),
            auth_path: auth_path.clone(),
        },
    ))
    .unwrap();
    let base = proxy.base_url();

    // Index + model list.
    let (status, body) = call("GET", &format!("{base}/"), &[], None);
    assert_eq!(status, 200, "body: {body}");
    let index: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        index["openaiBaseUrl"].as_str().unwrap(),
        format!("{base}/v1")
    );
    assert_eq!(index["anthropicBaseUrl"].as_str().unwrap(), base.as_str());

    let (status, body) = call("GET", &format!("{base}/v1/models"), &[], None);
    assert_eq!(status, 200, "body: {body}");
    let models: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(models["object"], "list");
    assert!(!models["data"].as_array().unwrap().is_empty());

    // OpenAI non-stream: aggregated from upstream SSE, unknown model falls back.
    let (status, body) = call(
        "POST",
        &format!("{base}/v1/chat/completions"),
        &[("Content-Type", "application/json")],
        Some(r#"{"model":"gpt-4o","stream":false,"messages":[{"role":"user","content":"hi"}]}"#),
    );
    assert_eq!(status, 200, "body: {body}");
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["object"], "chat.completion");
    assert_eq!(parsed["model"], "deepseek-v4.1-flash");
    assert_eq!(parsed["choices"][0]["message"]["content"], "你好，世界");
    assert_eq!(parsed["choices"][0]["finish_reason"], "stop");
    assert_eq!(parsed["usage"]["total_tokens"], 12);

    {
        let seen = mock.seen.lock().unwrap();
        let last = seen.last().unwrap();
        assert_eq!(last.method, "POST");
        assert_eq!(last.url, "/v2/chat/completions");
        assert_eq!(
            last.header("authorization"),
            Some(format!("Bearer {TOKEN_A}").as_str())
        );
        let sent: Value = serde_json::from_str(&last.body).unwrap();
        assert_eq!(sent["model"], "deepseek-v4.1-flash");
        assert_eq!(sent["stream"], true);
    }

    // OpenAI streaming: translates upstream SSE to the requested model name.
    let agent = ureq::AgentBuilder::new().build();
    let resp = agent
        .post(&format!("{base}/v1/chat/completions"))
        .set("Content-Type", "application/json")
        .send_string(r#"{"model":"gpt-4o-mini","stream":true,"messages":[{"role":"user","content":"hi"}]}"#)
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert!(resp.header("content-type").unwrap_or("").contains("text/event-stream"));
    let sse = resp.into_string().unwrap();
    assert!(sse.contains("你好"), "sse: {sse}");
    assert!(sse.contains("data: [DONE]"), "sse: {sse}");
    {
        let seen = mock.seen.lock().unwrap();
        let sent: Value = serde_json::from_str(&seen.last().unwrap().body).unwrap();
        assert_eq!(sent["model"], "deepseek-v4.1-flash");
    }

    // Anthropic non-stream.
    let (status, body) = call(
        "POST",
        &format!("{base}/v1/messages"),
        &[
            ("Content-Type", "application/json"),
            ("x-api-key", "anything"),
            ("anthropic-version", "2023-06-01"),
        ],
        Some(r#"{"model":"claude-sonnet-4-5","max_tokens":128,"system":"be brief","messages":[{"role":"user","content":"hi"}]}"#),
    );
    assert_eq!(status, 200, "body: {body}");
    let msg: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(msg["type"], "message");
    assert_eq!(msg["role"], "assistant");
    assert_eq!(msg["model"], "deepseek-v4.1-flash");
    assert_eq!(msg["content"][0]["type"], "text");
    assert_eq!(msg["content"][0]["text"], "你好，世界");
    assert_eq!(msg["stop_reason"], "end_turn");
    assert_eq!(msg["usage"]["input_tokens"], 8);
    assert_eq!(msg["usage"]["output_tokens"], 4);
    {
        let seen = mock.seen.lock().unwrap();
        let last = seen.last().unwrap();
        assert_eq!(last.url, "/v2/chat/completions");
        let sent: Value = serde_json::from_str(&last.body).unwrap();
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["messages"][0]["content"], "be brief");
        assert_eq!(sent["messages"][1]["role"], "user");
    }

    // Anthropic streaming.
    let resp = agent
        .post(&format!("{base}/v1/messages"))
        .set("Content-Type", "application/json")
        .set("x-api-key", "anything")
        .send_string(r#"{"model":"claude-sonnet-4-5","max_tokens":128,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#)
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert!(resp.header("content-type").unwrap_or("").contains("text/event-stream"));
    let sse = resp.into_string().unwrap();
    for event in ["event: message_start", "event: content_block_delta", "event: message_stop"] {
        assert!(sse.contains(event), "missing {event} in: {sse}");
    }
    assert!(sse.contains("你好") && sse.contains("，世界"), "sse: {sse}");

    let _ = fs::remove_dir_all(&dir);
}
