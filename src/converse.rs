use serde_json::{json, Value};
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
    region: String,
    model: String,
    infer: Value,
}

impl Converse {
    pub fn new(token: String, region: String, model: String, max_tokens: u32) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            agent,
            token,
            region,
            model,
            infer: json!({ "maxTokens": max_tokens }),
        }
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
            let body = json!({
                "system": [{ "text": system }],
                "messages": messages,
                "toolConfig": errand::spec()
            });

            let mut resp = self.send(body)?;

            if let Some(usage) = resp.get("usage") {
                eprintln!("usage: {usage}");
                for k in ["inputTokens", "outputTokens", "totalTokens"] {
                    let n = turn.usage[k].as_u64().unwrap_or(0) + usage[k].as_u64().unwrap_or(0);
                    turn.usage[k] = json!(n);
                }
            }

            let message = resp["output"]["message"].take();
            if message.is_null() {
                return Err(format!("unexpected response: {resp}"));
            }
            messages.as_array_mut().unwrap().push(message);
            let message = messages.as_array().unwrap().last().unwrap();

            // every assistant message may carry reasoning — collect it verbatim
            for thought in thoughts_of(message) {
                eprintln!("··· {thought}");
                turn.thoughts.push(thought);
            }

            if resp["stopReason"].as_str() == Some("tool_use") {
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
            if let Some(text) = block["text"].as_str() {
                eprintln!("--- {text}");
            }
            if let Some(tu) = block.get("toolUse") {
                let result = match tu["input"]["command"].as_str() {
                    Some(command) if !command.is_empty() => {
                        eprintln!("$ {command}");
                        thoughts.push(format!("$ {command}"));
                        errand::run(command)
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

    /// One POST to the Converse endpoint.
    fn send(&self, mut body: Value) -> Result<Value, String> {
        body["inferenceConfig"] = self.infer.clone();
        let url = format!(
            "https://bedrock-runtime.{}.amazonaws.com/model/{}/converse",
            self.region, self.model
        );
        let t = Instant::now();
        let mut res = self
            .agent
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send_json(&body)
            .map_err(|e| format!("request failed: {e}"))?;
        let status = res.status();
        eprintln!("{}ms converse → {status}", t.elapsed().as_millis());
        let json: Value = res
            .body_mut()
            .read_json()
            .map_err(|e| format!("bad response: {e}"))?;
        if !status.is_success() {
            return Err(format!("HTTP {status}: {json}"));
        }
        Ok(json)
    }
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
