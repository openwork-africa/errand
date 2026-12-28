use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const HISTORY_DIR: &str = "history";

/// A unique stamp for transaction ids and inbox files — UTC millis + nanos.
pub fn stamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}-{:09}", now.as_millis(), now.subsec_nanos())
}

/// Persist the raw Converse history for a transaction dir.
pub fn save_state(dir: &Path, messages: &Value) -> io::Result<()> {
    fs::write(
        dir.join("messages.json"),
        serde_json::to_string_pretty(messages).unwrap_or_else(|_| "[]".into()),
    )
}

/// Load a transaction's history — empty when absent or unreadable.
pub fn load_state(dir: &Path) -> Value {
    fs::read_to_string(dir.join("messages.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| Value::Array(vec![]))
}

/// Write the flattened conversation to `<dir>/history/<timestamp>.md` — a new
/// file per run, nothing overwritten. `skip` drops messages already archived
/// by earlier calls, so each file holds only its own exchange.
pub fn save(dir: &Path, messages: &Value, skip: usize) -> io::Result<PathBuf> {
    let dir = dir.join(HISTORY_DIR);
    fs::create_dir_all(&dir)?;
    let path = dir.join(filename(&dir));
    fs::write(&path, to_markdown(messages, skip))?;
    Ok(path)
}

fn filename(dir: &Path) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let tod = secs.rem_euclid(86_400);
    let base = format!(
        "{y:04}-{m:02}-{d:02}T{:02}-{:02}-{:02}Z",
        tod / 3600,
        tod % 3600 / 60,
        tod % 60
    );
    let candidate = format!("{base}.md");
    if dir.join(&candidate).exists() {
        format!("{base}-{}.md", now.subsec_nanos())
    } else {
        candidate
    }
}

/// Days since Unix epoch → (year, month, day) in UTC.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A node's content blocks — a slice, not a copy.
fn blocks(node: &Value) -> &[Value] {
    node["content"].as_array().map_or(&[], |a| a)
}

fn to_markdown(messages: &Value, skip: usize) -> String {
    let mut md = String::from("# Conversation\n");
    let msgs = messages.as_array().map_or(&[][..], |m| &m[..]);
    for msg in msgs.iter().skip(skip) {
        let role = msg["role"].as_str().unwrap_or("unknown");
        for block in blocks(msg) {
            if let Some(rc) = block.get("reasoningContent") {
                let thought = rc["reasoningText"]["text"]
                    .as_str()
                    .unwrap_or("(reasoning redacted)");
                md.push_str(&format!("\n### reasoning\n\n{thought}\n"));
            }
            if let Some(text) = block["text"].as_str() {
                md.push_str(&format!("\n## {role}\n\n{text}\n"));
            }
            if let Some(tu) = block.get("toolUse") {
                let name = tu["name"].as_str().unwrap_or("tool");
                let command = tu["input"]["command"].as_str().unwrap_or("");
                md.push_str(&format!("\n### {role} → {name}\n\n```sh\n{command}\n```\n"));
            }
            if let Some(tr) = block.get("toolResult") {
                md.push_str(&format!("\n### errand result\n\n```\n{}\n```\n", result_body(tr)));
            }
        }
    }
    md
}

fn result_body(tr: &Value) -> String {
    for content in blocks(tr) {
        if let Some(text) = content["text"].as_str() {
            return text.to_string();
        }
        if let Some(json) = content.get("json") {
            let exit = json["exit_code"]
                .as_i64()
                .map(|c| format!("exit_code: {c}\n"))
                .unwrap_or_default();
            let stdout = json["stdout"].as_str().unwrap_or("");
            let stderr = json["stderr"].as_str().unwrap_or("");
            let err = if stderr.is_empty() {
                String::new()
            } else {
                format!("\nstderr:\n{stderr}")
            };
            let err = match json["error"].as_str() {
                Some(e) => format!("\nerror: {e}"),
                None => err,
            };
            return format!("{exit}{stdout}{err}");
        }
    }
    "(empty result)".to_string()
}
