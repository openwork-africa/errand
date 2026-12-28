use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tiny_http::{Response, Server};

struct Fixture {
    dir: PathBuf,
    cli: Command,
}

impl Fixture {
    fn new() -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "errand-{}-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed),
            errand::transcript::stamp()
        ));
        fs::create_dir(&dir).unwrap();
        let mut cli = Command::new(env!("CARGO_BIN_EXE_errand"));
        cli.current_dir(&dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("ERRAND_API", "openai")
            .env("ERRAND_MODEL", "env-model")
            .env("ERRAND_BASE_URL", "http://127.0.0.1:0")
            .env("ERRAND_API_KEY", "mock-key")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Self { dir, cli }
    }

    fn run(&mut self, input: &str, responses: Vec<(u16, Value)>) -> (Output, Vec<Value>) {
        let server = Server::http("127.0.0.1:0").unwrap();
        self.cli.env(
            "ERRAND_BASE_URL",
            format!("http://{}/v1", server.server_addr()),
        );
        let mut child = self.cli.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let mut requests = Vec::new();
        for (status, response) in responses {
            let mut request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("missing model request");
            assert!(
                request
                    .headers()
                    .iter()
                    .any(|h| h.field.equiv("Authorization") && h.value == "Bearer mock-key")
            );
            assert!(matches!(
                request.url(),
                "/v1/chat/completions" | "/v1/model/env-model/converse"
            ));
            requests.push(serde_json::from_reader(request.as_reader()).unwrap());
            request
                .respond(Response::from_string(response.to_string()).with_status_code(status))
                .unwrap();
        }
        drop(server);
        let out = child.wait_with_output().unwrap();
        (out, requests)
    }

    fn assert_empty(&self) {
        assert_eq!(fs::read_dir(&self.dir).unwrap().count(), 0);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn input() -> Value {
    json!({"messages":[{"role":"user","content":[{"text":"hello"}]}]})
}

fn conversation() -> Value {
    json!({"messages":[
        {"role":"user","content":[{"text":"first"}]},
        {"role":"assistant","content":[{"text":"answer"},{"text":"follow-up"}]},
        {"role":"user","content":[{"text":"observer\nnotes"},{"text":"current request"}]}
    ]})
}

fn reply() -> Value {
    json!({
        "choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"one\ntwo"}}],
        "usage":{"prompt_tokens":3,"completion_tokens":2},
    })
}

fn shell(command: &str) -> Value {
    json!({
        "choices":[{"finish_reason":"tool_calls","message":{
            "role":"assistant", "content":"private plan",
            "tool_calls":[{"id":"a","type":"function","function":{
                "name":"errand","arguments":json!({"command":command}).to_string()
            }}]
        }}],
        "usage":{"prompt_tokens":8,"completion_tokens":1},
    })
}

fn result(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());
    assert_eq!(std::str::from_utf8(&out.stdout).unwrap().lines().count(), 1);
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn version_and_help_exit_without_credentials_or_tasks() {
    for flag in ["--version", "-V", "--help", "-h"] {
        let mut f = Fixture::new();
        f.cli.arg(flag).env_remove("ERRAND_API_KEY");
        let out = f.cli.output().unwrap();
        assert!(out.status.success(), "{flag}: {out:?}");
        assert!(out.stderr.is_empty());
        let text = String::from_utf8(out.stdout).unwrap();
        if flag == "--version" || flag == "-V" {
            assert_eq!(text, concat!("errand ", env!("CARGO_PKG_VERSION"), "\n"));
        } else {
            assert!(text.starts_with("Usage: errand "));
        }
        f.assert_empty();
    }
}

#[test]
fn sends_complete_context_without_shell_or_transcript() {
    let mut f = Fixture::new();
    f.cli.args(["--messages-stdin", "--model", "override"]);
    let mut input = conversation();
    input["system"] = json!("private instructions");
    let (out, calls) = f.run(&input.to_string(), vec![(200, reply())]);
    assert_eq!(calls[0]["model"], "override");
    assert_eq!(
        calls[0]["messages"],
        json!([
            {"role":"system","content":"private instructions"},
            {"role":"user","content":"first"},
            {"role":"assistant","content":"answer\nfollow-up"},
            {"role":"user","content":"observer\nnotes\ncurrent request"}
        ])
    );
    assert!(calls[0].get("tools").is_none());
    assert_eq!(
        result(out),
        json!({"reply":"one\ntwo","usage":{"input":3,"output":2}})
    );
    f.assert_empty();
}

#[test]
fn refuses_unsolicited_or_unknown_commands_before_running_any() {
    let mut f = Fixture::new();
    f.cli.arg("--messages-stdin");
    let mut mixed = shell("touch marker");
    let mut unknown = mixed["choices"][0]["message"]["tool_calls"][0].clone();
    unknown["function"]["name"] = json!("unknown");
    mixed["choices"][0]["message"]["tool_calls"]
        .as_array_mut()
        .unwrap()
        .push(unknown);
    let mut bad_stop = shell("touch marker");
    bad_stop["choices"][0]["finish_reason"] = json!("stop");
    for (allow, response) in [
        (false, shell("touch marker")),
        (false, bad_stop),
        (true, mixed),
    ] {
        let mut body = input();
        body["allowShell"] = json!(allow);
        let (out, _) = f.run(&body.to_string(), vec![(200, response)]);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, b"errand could not complete the request\n");
        f.assert_empty();
    }
}

#[test]
fn explicit_shell_removes_provider_keys_and_sums_usage() {
    let mut f = Fixture::new();
    f.cli
        .arg("--messages-stdin")
        .env("OPENAI_API_KEY", "another-key")
        .env("AWS_BEARER_TOKEN_BEDROCK", "third-key")
        .env("AWS_SECRET_ACCESS_KEY", "secret-key")
        .env("ERRAND_ENV_FILE", "private-file")
        .env("WORKSPACE_NAME", "present");
    let mut body = input();
    body["allowShell"] = json!(true);
    let command = r#"test -z "$ERRAND_API_KEY$OPENAI_API_KEY$AWS_BEARER_TOKEN_BEDROCK$AWS_SECRET_ACCESS_KEY$ERRAND_ENV_FILE" && printf %s "$WORKSPACE_NAME""#;
    let (out, calls) = f.run(
        &body.to_string(),
        vec![(200, shell(command)), (200, reply())],
    );
    assert_eq!(calls[0]["tools"][0]["function"]["name"], "errand");
    assert_eq!(calls[0]["model"], "env-model");
    assert_eq!(
        calls[0]["messages"],
        json!([{"role":"user","content":"hello"}])
    );
    let tool = &calls[1]["messages"][2];
    assert_eq!(tool["role"], "tool");
    assert_eq!(tool["tool_call_id"], "a");
    let output: Value = serde_json::from_str(tool["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        output,
        json!({"exit_code":0,"stdout":"present","stderr":""})
    );
    assert_eq!(
        result(out),
        json!({"reply":"one\ntwo","usage":{"input":11,"output":3}})
    );
    f.assert_empty();
}

#[test]
fn bedrock_keeps_reasoning_private_and_defaults_usage_to_zero() {
    let mut f = Fixture::new();
    f.cli.arg("--messages-stdin").env("ERRAND_API", "bedrock");
    let response = json!({
        "output":{"message":{"role":"assistant","content":[
            {"reasoningContent":{"reasoningText":{"text":"private reasoning"}}},
            {"text":"ok"}
        ]}},
        "stopReason":"end_turn"
    });
    let input = conversation();
    let (out, calls) = f.run(&input.to_string(), vec![(200, response)]);
    assert!(calls[0].get("toolConfig").is_none());
    assert!(calls[0].get("system").is_none());
    assert_eq!(calls[0]["messages"], input["messages"]);
    assert_eq!(
        result(out),
        json!({"reply":"ok","usage":{"input":0,"output":0}})
    );
    f.assert_empty();
}

#[test]
fn failed_requests_do_not_report_provider_bodies() {
    let mut f = Fixture::new();
    f.cli.arg("--messages-stdin");
    let (out, _) = f.run(
        &input().to_string(),
        vec![(500, json!({"error":"private mock-key"}))],
    );
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"errand could not complete the request\n");
    f.assert_empty();
}

#[test]
fn positional_cli_still_prints_plain_text_and_saves_history() {
    let mut f = Fixture::new();
    f.cli.arg("hello");
    let (out, calls) = f.run("", vec![(200, reply())]);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"one\ntwo\n");
    assert_eq!(calls[0]["tools"][0]["function"]["name"], "errand");
    assert_eq!(fs::read_dir(f.dir.join("history")).unwrap().count(), 1);
}
