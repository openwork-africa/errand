//! One caller-owned exchange. Only the final reply and token counts leave this process.
use crate::{config, converse::Converse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Read;

const INPUT_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    #[serde(default)]
    system: String,
    messages: Vec<Message>,
    #[serde(default)]
    allow_shell: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: Role,
    content: Vec<TextBlock>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    User,
    Assistant,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TextBlock {
    text: String,
}

fn request(input: impl Read) -> Result<Request, &'static str> {
    let mut bytes = Vec::new();
    input
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "could not read messages")?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err("messages input exceeds 8 MiB");
    }
    // Serde also accepts positional structs. Require a named allowShell field.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a messages object");
    }
    let request: Request = serde_json::from_slice(&bytes).map_err(|_| "invalid messages JSON")?;
    if !matches!(request.messages.last().map(|m| &m.role), Some(Role::User)) {
        return Err("messages must end with a user request");
    }
    for message in &request.messages {
        if message.content.is_empty() || message.content.iter().any(|b| b.text.trim().is_empty()) {
            return Err("every message needs non-empty text");
        }
    }
    Ok(request)
}

pub fn run(llm: config::Llm, input: impl Read) -> Result<Value, &'static str> {
    let request = request(input)?;
    let key = config::read_api_key().map_err(|_| "model API key is unavailable")?;
    if key.trim().is_empty() {
        return Err("model API key is unavailable");
    }
    let mut messages = serde_json::to_value(request.messages).map_err(|_| "invalid messages")?;
    let base = llm.base_url();
    let model =
        Converse::new(key, llm.api, base, llm.model, llm.max_tokens).managed(request.allow_shell);
    // Provider errors may echo prompts, credentials or tool output. Keep them off both CLI streams.
    let turn = model
        .converse(&request.system, &mut messages)
        .map_err(|_| "errand could not complete the request")?;
    if turn.reply.trim().is_empty() {
        return Err("model returned no reply");
    }
    Ok(json!({
        "reply": turn.reply,
        "usage": { "input": turn.usage["inputTokens"], "output": turn.usage["outputTokens"] }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_context_and_shell_permissions() {
        for input in [
            r#"["",[{"role":"user","content":[{"text":"ok"}]}],true]"#,
            r#"{"messages":[]}"#,
            r#"{"messages":[{"role":"system","content":[{"text":"no"}]}]}"#,
            r#"{"messages":[{"role":"assistant","content":[{"text":"no"}]}]}"#,
            r#"{"messages":[{"role":"user","content":[{"text":" "}]}]}"#,
            r#"{"messages":[{"role":"user","content":[{"text":"ok","toolUse":{}}]}]}"#,
            r#"{"messages":[{"role":"user","content":[{"text":"ok"}]}],"allowShell":"true"}"#,
            r#"{"messages":[{"role":"user","content":[{"text":"ok"}]}],"allowShell":false,"allowShell":true}"#,
        ] {
            assert!(request(input.as_bytes()).is_err(), "{input}");
        }
    }

    #[test]
    fn stops_reading_over_limit_without_parsing() {
        let mut input = std::io::repeat(b' ').take(INPUT_LIMIT * 2);
        assert!(matches!(
            request(&mut input),
            Err("messages input exceeds 8 MiB")
        ));
        assert_eq!(input.limit(), INPUT_LIMIT - 1);
    }
}
