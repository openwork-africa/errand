use serde_json::{Value, json};
use std::time::Instant;

use crate::config::{self, SYSTEM_PROMPT};
use crate::errand;

/// One completed exchange: the model's final text, its thoughts — every
/// reasoning block it emitted and every errand it chose, in order — and the
/// token usage summed across every API turn.
pub struct Turn {
    pub reply: String,
    pub thoughts: Vec<String>,
    pub usage: Value,
}

#[derive(Clone)]
pub struct Converse {
    agent: ureq::Agent,
    token: String,
    api: config::Api,
    base_url: String,
    model: String,
    infer: Value,
    managed: bool,
    allow_shell: bool,
}

impl Converse {
    pub fn new(
        token: String,
        api: config::Api,
        base_url: String,
        model: String,
        max_tokens: u32,
    ) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            agent,
            token,
            api,
            base_url: base_url.trim_end_matches('/').to_string(),
            model,
            infer: json!({ "maxTokens": max_tokens }),
            managed: false,
            allow_shell: true,
        }
    }

    /// Caller-owned history and output. Shell access requires an explicit opt-in.
    pub(crate) fn managed(mut self, allow_shell: bool) -> Self {
        self.managed = true;
        self.allow_shell = allow_shell;
        self
    }

    /// Extra inferenceConfig fields — temperature, top_p, stopSequences…
    /// merged in once here instead of on every request.
    pub fn with_inference(mut self, extra: Value) -> Self {
        if let Some(obj) = extra.as_object() {
            for (k, v) in obj {
                self.infer[k] = v.clone();
            }
        }
        self
    }

    /// The model id this Converse calls.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// The whole method with the built-in system prompt.
    pub fn run(&self, messages: &mut Value) -> Result<Turn, String> {
        self.converse(SYSTEM_PROMPT, messages)
    }

    /// The whole method: history goes in, the model decides — if errand, each
    /// call runs and its result loops back into history — repeat until a text
    /// reply (end_turn) or the turn cap.
    pub fn converse(&self, system: &str, messages: &mut Value) -> Result<Turn, String> {
        let mut turn = Turn {
            reply: String::new(),
            thoughts: Vec::new(),
            usage: json!({ "inputTokens": 0, "outputTokens": 0, "totalTokens": 0 }),
        };
        let max_turns = config::max_turns();
        for _ in 0..max_turns {
            let mut body = json!({ "messages": messages });
            if !self.managed || !system.is_empty() {
                body["system"] = json!([{ "text": system }]);
            }
            if self.allow_shell {
                body["toolConfig"] = errand::spec();
            }

            let mut resp = self.send(body)?;

            if let Some(usage) = resp.get("usage") {
                if !self.managed {
                    eprintln!("usage: {usage}");
                }
                for k in ["inputTokens", "outputTokens", "totalTokens"] {
                    let n = turn.usage[k]
                        .as_u64()
                        .unwrap_or(0)
                        .saturating_add(usage[k].as_u64().unwrap_or(0));
                    turn.usage[k] = json!(n);
                }
            }

            let message = resp["output"]["message"].take();
            if message.is_null() {
                return Err(format!("unexpected response: {resp}"));
            }
            let tool_turn = resp["stopReason"] == "tool_use";
            if self.managed {
                // Validate the whole batch before executing anything, even if
                // the provider sent calls without the matching stop reason.
                let mut calls = blocks(&message)
                    .iter()
                    .filter_map(|b| b.get("toolUse"))
                    .peekable();
                if tool_turn != calls.peek().is_some()
                    || (tool_turn && !self.allow_shell)
                    || calls.any(|c| c["name"] != "errand" || !c["input"]["command"].is_string())
                {
                    return Err("unexpected tool request".into());
                }
            }
            messages.as_array_mut().unwrap().push(message);
            let message = messages.as_array().unwrap().last().unwrap();

            // every assistant message may carry reasoning — collect it verbatim
            if !self.managed {
                for thought in thoughts_of(message) {
                    eprintln!("··· {thought}");
                    turn.thoughts.push(thought);
                }
            }

            if tool_turn {
                // if errand: run each one, push the errand results into history
                let results = self.errands(message, &mut turn.thoughts);
                messages
                    .as_array_mut()
                    .unwrap()
                    .push(json!({ "role": "user", "content": results }));
            } else {
                // end_turn: plain text is the reply
                turn.reply = text_of(message);
                return Ok(turn);
            }
        }
        Err(format!("stopped: reached {max_turns} turns"))
    }

    /// Run every errand the model asked for; each result is keyed back to its
    /// toolUseId so the model can pair them next turn.
    fn errands(&self, message: &Value, thoughts: &mut Vec<String>) -> Vec<Value> {
        let mut results = Vec::new();
        for block in blocks(message) {
            if !self.managed
                && let Some(text) = block["text"].as_str()
            {
                eprintln!("--- {text}");
            }
            if let Some(tu) = block.get("toolUse") {
                let result = match tu["input"]["command"].as_str() {
                    Some(command) if !command.is_empty() => {
                        if !self.managed {
                            eprintln!("$ {command}");
                            thoughts.push(format!("$ {command}"));
                        }
                        let t = Instant::now();
                        let result = errand::run(command);
                        if !self.managed {
                            eprintln!("    {}ms", t.elapsed().as_millis());
                        }
                        result
                    }
                    _ => json!({ "error": "errand call missing input.command" }),
                };
                results.push(json!({
                    "toolResult": {
                        "toolUseId": tu["toolUseId"],
                        "content": [{ "json": result }]
                    }
                }));
            }
        }
        results
    }

    /// One POST in the provider's wire format; the response always comes back
    /// Converse-shaped, so the loop above is provider-agnostic.
    fn send(&self, body: Value) -> Result<Value, String> {
        let (url, req) = match self.api {
            config::Api::Converse => {
                let mut body = body;
                body["inferenceConfig"] = self.infer.clone();
                (
                    format!("{}/model/{}/converse", self.base_url, self.model),
                    body,
                )
            }
            config::Api::OpenAi => (
                format!("{}/chat/completions", self.base_url),
                to_openai(&body, &self.model, &self.infer),
            ),
        };
        let t = Instant::now();
        let mut res = self
            .agent
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send_json(&req)
            .map_err(|e| format!("request failed: {e}"))?;
        let status = res.status();
        if !self.managed {
            eprintln!("{}ms converse → {status}", t.elapsed().as_millis());
        }
        let json: Value = res
            .body_mut()
            .read_json()
            .map_err(|e| format!("bad response: {e}"))?;
        if !status.is_success() {
            return Err(format!("HTTP {status}: {json}"));
        }
        Ok(match self.api {
            config::Api::Converse => json,
            config::Api::OpenAi => from_openai(json),
        })
    }
}

/// Converse-shaped request → OpenAI chat-completions request.
fn to_openai(body: &Value, model: &str, infer: &Value) -> Value {
    let mut messages = Vec::new();
    if let Some(text) = body["system"]
        .as_array()
        .and_then(|s| s.first())
        .and_then(|b| b["text"].as_str())
    {
        messages.push(json!({ "role": "system", "content": text }));
    }
    for m in body["messages"].as_array().map_or(&[][..], |a| a) {
        let mut texts = Vec::new();
        let mut tool_calls = Vec::new();
        for b in blocks(m) {
            if let Some(t) = b["text"].as_str() {
                texts.push(t.to_string());
            }
            if let Some(tr) = b.get("toolResult") {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tr["toolUseId"],
                    "content": tr["content"][0]["json"].to_string(),
                }));
            }
            if let Some(tu) = b.get("toolUse") {
                tool_calls.push(json!({
                    "id": tu["toolUseId"],
                    "type": "function",
                    "function": { "name": tu["name"], "arguments": tu["input"].to_string() },
                }));
            }
        }
        if m["role"] == "user" && !texts.is_empty() {
            messages.push(json!({ "role": "user", "content": texts.join("\n") }));
        }
        if m["role"] == "assistant" {
            let mut msg = json!({ "role": "assistant", "content": texts.join("\n") });
            if !tool_calls.is_empty() {
                msg["tool_calls"] = json!(tool_calls);
            }
            messages.push(msg);
        }
    }

    // the errand tool, OpenAI-shaped — reuse the canonical spec
    let tools: Vec<Value> = body["toolConfig"]["tools"]
        .as_array()
        .map_or(&[][..], |a| a)
        .iter()
        .map(|t| {
            let s = &t["toolSpec"];
            json!({
                "type": "function",
                "function": {
                    "name": s["name"],
                    "description": s["description"],
                    "parameters": s["inputSchema"]["json"],
                }
            })
        })
        .collect();

    let mut req = json!({ "model": model, "messages": messages });
    if !tools.is_empty() {
        req["tools"] = Value::Array(tools);
    }
    for (k, v) in infer.as_object().into_iter().flatten() {
        let key = match k.as_str() {
            "maxTokens" => "max_tokens",
            "topP" => "top_p",
            "stopSequences" => "stop",
            other => other,
        };
        req[key] = v.clone();
    }
    req
}

/// OpenAI chat-completion response → Converse-shaped response.
fn from_openai(resp: Value) -> Value {
    let choice = &resp["choices"][0];
    let msg = &choice["message"];
    let mut content = Vec::new();
    if let Some(text) = msg["content"].as_str().filter(|t| !t.is_empty()) {
        content.push(json!({ "text": text }));
    }
    for tc in msg["tool_calls"].as_array().map_or(&[][..], |a| a) {
        let args = tc["function"]["arguments"]
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(json!({}));
        content.push(json!({
            "toolUse": {
                "toolUseId": tc["id"],
                "name": tc["function"]["name"],
                "input": args,
            }
        }));
    }
    json!({
        "output": { "message": { "role": "assistant", "content": content } },
        "stopReason": if choice["finish_reason"] == "tool_calls" { "tool_use" } else { "end_turn" },
        "usage": {
            "inputTokens": resp["usage"]["prompt_tokens"],
            "outputTokens": resp["usage"]["completion_tokens"],
            "totalTokens": resp["usage"]["total_tokens"],
        },
    })
}

/// A message's content blocks — a slice, not a copy.
fn blocks(message: &Value) -> &[Value] {
    message["content"].as_array().map_or(&[], |a| a)
}

/// The model's reasoning, verbatim — reasoningContent blocks must stay
/// unmodified in history (their signature protects against tampering), so we
/// only ever read them, never rewrite.
fn thoughts_of(message: &Value) -> Vec<String> {
    blocks(message)
        .iter()
        .filter_map(|b| {
            let rc = &b["reasoningContent"];
            if rc.get("redactedContent").is_some() {
                return Some("(reasoning redacted)".to_string());
            }
            rc["reasoningText"]["text"].as_str().map(String::from)
        })
        .collect()
}

fn text_of(message: &Value) -> String {
    blocks(message)
        .iter()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
