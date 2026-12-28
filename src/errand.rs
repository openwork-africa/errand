use serde_json::{Value, json};
use std::process::Command;

use crate::config;

/// The `errand` tool spec: converse decides *if errand*, then calls this with
/// a `command` — run through `bash -c`, unrestricted.
pub fn spec() -> Value {
    json!({
        "tools": [{
            "toolSpec": {
                "name": "errand",
                "description": "Run an errand: execute a bash command in the current workspace via `bash -c`. Returns exit_code, stdout and stderr.",
                "inputSchema": {
                    "json": {
                        "type": "object",
                        "properties": {
                            "command": {
                                "type": "string",
                                "description": "The bash command to execute"
                            }
                        },
                        "required": ["command"]
                    }
                }
            }
        }]
    })
}

fn truncate(s: &str) -> &str {
    let max = config::max_output_chars();
    if s.len() <= max {
        return s;
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

/// Run one errand: `bash -c <command>`, result becomes the errand result fed
/// back into history.
pub fn run(command: &str) -> Value {
    let mut shell = Command::new("bash");
    for key in config::KEY_NAMES {
        shell.env_remove(key);
    }
    shell
        .env_remove("ERRAND_ENV_FILE")
        .env_remove("AWS_ACCESS_KEY_ID")
        .env_remove("AWS_SECRET_ACCESS_KEY")
        .env_remove("AWS_SESSION_TOKEN");
    let result = shell.arg("-c").arg(command).output();
    match result {
        Ok(out) => json!({
            "exit_code": out.status.code().unwrap_or(-1),
            "stdout": truncate(&String::from_utf8_lossy(&out.stdout)),
            "stderr": truncate(&String::from_utf8_lossy(&out.stderr)),
        }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}
