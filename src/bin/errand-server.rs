use errand::config::Llm;
use errand::converse::Converse;
use errand::transcript;
use errand::{agent, config, watch};
use serde_json::{json, Value};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response, Server};

type Reply = Response<std::io::Cursor<Vec<u8>>>;

/// One safe path segment — handles and transaction ids both name folders.
fn safe_seg(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !matches!(s, "." | "..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A handle names a folder: agents/<handle>/.
fn user_dir(handle: &str) -> Option<PathBuf> {
    safe_seg(handle).then(|| Path::new("agents").join(handle))
}

/// `?key=<value>` from a request url.
fn query<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    url.split_once('?')
        .and_then(|(_, q)| {
            q.split('&')
                .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        })
        .filter(|v| !v.is_empty())
}

fn cors(body: String) -> Reply {
    Response::from_string(body)
        .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
        .with_header(Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap())
        .with_header(Header::from_bytes("Access-Control-Allow-Headers", "Content-Type").unwrap())
        .with_header(Header::from_bytes("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS").unwrap())
}

fn respond(body: Value, status: u16) -> Reply {
    cors(body.to_string()).with_status_code(status)
}

/// The request's JSON body — empty object when unreadable.
fn body_json(request: &mut Request) -> Value {
    let mut body = String::new();
    let _ = request.as_reader().read_to_string(&mut body);
    serde_json::from_str(&body).unwrap_or(json!({}))
}

/// OpenAI-style error envelope.
fn oai_error(message: &str, status: u16, err_type: &str) -> Reply {
    respond(
        json!({ "error": { "message": message, "type": err_type, "param": null, "code": null } }),
        status,
    )
}

/// OpenAI message content → plain text (string or [{type:"text",text}] parts).
fn content_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    content
        .as_array()
        .map_or(&[][..], |a| a)
        .iter()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// OpenAI messages → (client system text, Converse-format messages).
fn to_converse(msgs: &[Value]) -> (String, Value) {
    let mut system = String::new();
    let mut out = Vec::new();
    for m in msgs {
        let text = content_text(&m["content"]);
        match m["role"].as_str() {
            Some("system") => {
                if !system.is_empty() {
                    system.push_str("\n\n");
                }
                system.push_str(&text);
            }
            Some(role @ ("user" | "assistant")) => {
                out.push(json!({ "role": role, "content": [{ "text": text }] }));
            }
            _ => {}
        }
    }
    (system, json!(out))
}

/// OpenAI request → Converse inferenceConfig — absent fields inject nothing.
fn inference_of(req: &Value) -> Value {
    let mut infer = json!({});
    if let Some(t) = req["temperature"].as_f64() {
        infer["temperature"] = json!(t);
    }
    if let Some(p) = req["top_p"].as_f64() {
        infer["topP"] = json!(p);
    }
    match &req["stop"] {
        Value::String(s) => infer["stopSequences"] = json!([s]),
        Value::Array(_) => infer["stopSequences"] = req["stop"].clone(),
        _ => {}
    }
    infer
}

/// The latest out/<name>.json in a transaction — names are timestamps.
fn latest_out(tx_dir: &Path) -> Option<Value> {
    let dir = tx_dir.join(watch::OUT_DIR);
    let latest = std::fs::read_dir(&dir)
        .ok()
        .and_then(|d| d.flatten().map(|e| e.path()).max())?;
    serde_json::from_str(&std::fs::read_to_string(latest).ok()?).ok()
}

/// POST /chat — the words go in as {"message"}; "to" names an agent whose
/// conversation lives on disk, none means the shared one.
fn post_chat(request: &mut Request, to: Option<&str>, shared: &Mutex<Value>, converse: &Converse) -> Reply {
    let req = body_json(request);
    let text = req["message"].as_str();
    let to = req["to"].as_str().or(to);

    match (text, to) {
        (_, Some(h)) if user_dir(h).is_none() => respond(json!({ "error": "bad handle" }), 400),
        // handled message → filed to agents/<to>/<tx>/inbox, a watcher worker
        // runs it; we wait on the matching out file.
        (Some(text), Some(h)) => {
            let base = user_dir(h).unwrap();
            let id = req["previous_response_id"]
                .as_str()
                .or_else(|| req["id"].as_str())
                .map(String::from)
                .unwrap_or_else(|| format!("tx_{}", transcript::stamp()));
            let tx_dir = base.join(&id);
            if !safe_seg(&id) {
                return respond(json!({ "error": "bad transaction id" }), 400);
            }
            if req["previous_response_id"].is_string() && !tx_dir.is_dir() {
                return respond(json!({ "error": "unknown transaction", "id": id }), 404);
            }

            let inbox = tx_dir.join(watch::INBOX_DIR);
            let name = format!("{}.json", transcript::stamp());
            let filed = std::fs::create_dir_all(&inbox)
                .and_then(|()| std::fs::write(inbox.join(&name), json!({ "message": text }).to_string()));
            if let Err(e) = filed {
                return respond(json!({ "error": e.to_string() }), 500);
            }

            let out_file = tx_dir.join(watch::OUT_DIR).join(&name);
            let deadline = Instant::now() + Duration::from_secs(120);
            let mut out = loop {
                if let Ok(s) = std::fs::read_to_string(&out_file) {
                    break serde_json::from_str::<Value>(&s).unwrap_or(json!({}));
                }
                if Instant::now() > deadline {
                    // the work continues — the client can poll it back via
                    // GET /chat?to=<handle>&id=<tx>
                    break json!({ "status": "pending" });
                }
                thread::sleep(Duration::from_millis(50));
            };
            out["id"] = json!(id);
            let status = if out["error"].is_string() {
                500
            } else if out["status"].as_str() == Some("pending") {
                202
            } else {
                200
            };
            respond(out, status)
        }
        // no handle → the shared conversation, synchronous
        (Some(text), None) => {
            let t = Instant::now();
            let mut msgs = shared.lock().unwrap();
            match agent::chat(converse, &mut msgs, text, Path::new(".")) {
                Ok(turn) => respond(
                    json!({ "reply": turn.reply, "thoughts": turn.thoughts, "ms": t.elapsed().as_millis() }),
                    200,
                ),
                Err(e) => respond(json!({ "error": e }), 500),
            }
        }
        _ => respond(json!({ "error": "expected {\"message\": \"...\"}" }), 400),
    }
}

/// POST /v1/chat/completions — OpenAI-compatible, stateless: the request's
/// messages are the conversation; no server-side history is touched.
fn v1_completions(request: &mut Request, token: &str, llm: &Llm) -> Reply {
    let req = body_json(request);
    if req["stream"].as_bool() == Some(true) {
        return oai_error("stream is not supported — set stream: false", 400, "invalid_request_error");
    }
    let Some(msgs) = req["messages"].as_array().filter(|m| !m.is_empty()) else {
        return oai_error(
            "expected {\"messages\": [{\"role\": \"user\", \"content\": \"...\"}]}",
            400,
            "invalid_request_error",
        );
    };

    let (client_system, mut convo) = to_converse(msgs);
    let system = if client_system.is_empty() {
        config::SYSTEM_PROMPT.to_string()
    } else {
        format!("{}\n\n{client_system}", config::SYSTEM_PROMPT)
    };
    let conv = Converse::new(
        token.to_string(),
        llm.api.clone(),
        llm.base_url(),
        req["model"].as_str().unwrap_or(&llm.model).to_string(),
        req["max_tokens"]
            .as_u64()
            .or_else(|| req["max_completion_tokens"].as_u64())
            .map(|n| n as u32)
            .unwrap_or(llm.max_tokens),
    )
    .with_inference(inference_of(&req));

    match conv.converse(&system, &mut convo) {
        Ok(turn) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            respond(
                json!({
                    "id": format!("chatcmpl-{now}"),
                    "object": "chat.completion",
                    "created": now,
                    "model": conv.model(),
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": turn.reply,
                            "thoughts": turn.thoughts,
                        },
                        "finish_reason": "stop",
                    }],
                    "usage": {
                        "prompt_tokens": turn.usage["inputTokens"],
                        "completion_tokens": turn.usage["outputTokens"],
                        "total_tokens": turn.usage["totalTokens"],
                    },
                }),
                200,
            )
        }
        Err(e) => oai_error(&e, 500, "server_error"),
    }
}

fn handle(request: &mut Request, converse: &Converse, shared: &Mutex<Value>, token: &str, llm: &Llm) -> Reply {
    let method = request.method().clone();
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or("");
    let to = query(&url, "to");
    let id = query(&url, "id");

    match (method, path) {
        (Method::Options, _) => cors(String::new()),

        (Method::Get, "/messages") => match (to, id) {
            // a transaction's history — to + id together name it
            (Some(h), Some(id)) => match (user_dir(h), safe_seg(id)) {
                (Some(dir), true) => respond(transcript::load_state(&dir.join(id)), 200),
                _ => respond(json!({ "error": "bad handle or transaction id" }), 400),
            },
            (None, None) => cors(shared.lock().unwrap().to_string()),
            _ => respond(json!({ "error": "expected /messages?to=<handle>&id=<tx>" }), 400),
        },

        // a transaction's latest reply — for agents polling
        (Method::Get, "/chat") => match (to, id) {
            (Some(h), Some(id)) => match (user_dir(h), safe_seg(id)) {
                (Some(dir), true) => match latest_out(&dir.join(id)) {
                    Some(mut out) => {
                        out["id"] = json!(id);
                        cors(out.to_string())
                    }
                    None => respond(json!({ "id": id, "status": "pending" }), 202),
                },
                _ => respond(json!({ "error": "bad handle or transaction id" }), 400),
            },
            _ => respond(json!({ "error": "expected /chat?to=<handle>&id=<tx>" }), 400),
        },

        (Method::Post, "/chat") => post_chat(request, to, shared, converse),

        (Method::Delete, "/chat") | (Method::Post, "/reset") => match to {
            // a handle's conversations live on disk — clearing removes
            // agents/<handle>/
            Some(h) => match user_dir(h) {
                Some(dir) => match std::fs::remove_dir_all(&dir) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        respond(json!({ "ok": true }), 200)
                    }
                    Err(e) => respond(json!({ "error": e.to_string() }), 500),
                    Ok(()) => respond(json!({ "ok": true }), 200),
                },
                None => respond(json!({ "error": "bad handle" }), 400),
            },
            None => {
                *shared.lock().unwrap() = json!([]);
                respond(json!({ "ok": true }), 200)
            }
        },

        (Method::Get, "/v1/models") => respond(
            json!({
                "object": "list",
                "data": [{ "id": llm.model, "object": "model", "created": 0, "owned_by": "errand" }]
            }),
            200,
        ),

        (Method::Post, "/v1/chat/completions") => v1_completions(request, token, llm),

        _ => respond(json!({ "error": "not found" }), 404),
    }
}

fn main() {
    let token = config::api_key();
    let mut port = config::port();
    let mut llm = config::llm();
    let mut dir: Option<String> = None;

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" if i + 1 < args.len() => {
                port = args[i + 1].parse().unwrap_or_else(|_| config::port());
                i += 1;
            }
            "--region" if i + 1 < args.len() => {
                llm.region = args[i + 1].clone();
                i += 1;
            }
            "--model" if i + 1 < args.len() => {
                llm.model = args[i + 1].clone();
                i += 1;
            }
            "--max-tokens" if i + 1 < args.len() => {
                llm.max_tokens = args[i + 1].parse().unwrap_or(llm.max_tokens);
                i += 1;
            }
            "--dir" if i + 1 < args.len() => {
                dir = Some(args[i + 1].clone());
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    if let Some(d) = dir {
        env::set_current_dir(&d).unwrap_or_else(|e| panic!("cannot chdir to {d}: {e}"));
    }
    eprintln!("workspace: {}", env::current_dir().unwrap().display());

    let converse = Converse::new(
        token.clone(),
        llm.api.clone(),
        llm.base_url(),
        llm.model.clone(),
        llm.max_tokens,
    );
    watch::spawn(PathBuf::from(watch::AGENTS_DIR), converse.clone());

    let server = Server::http(("127.0.0.1", port)).expect("bind server");
    eprintln!("errand-server on http://127.0.0.1:{port}");

    let shared = Arc::new(Mutex::new(json!([])));
    let token = Arc::new(token);
    let llm = Arc::new(llm);

    // one thread per request — a long-running /chat never stalls the others
    for request in server.incoming_requests() {
        let method = request.method().to_string();
        let url = request.url().to_string();
        let converse = converse.clone();
        let shared = shared.clone();
        let token = token.clone();
        let llm = llm.clone();
        thread::spawn(move || {
            let t = Instant::now();
            let mut request = request;
            let response = handle(&mut request, &converse, &shared, &token, &llm);
            eprintln!(
                "{}ms {method} {url} → {}",
                t.elapsed().as_millis(),
                response.status_code().0
            );
            let _ = request.respond(response);
        });
    }
}
