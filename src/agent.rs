use serde_json::{json, Value};
use std::path::Path;

use crate::converse::{Converse, Turn};
use crate::transcript;

/// CLI entry: fresh conversation, run to completion, archive the transcript.
pub fn run(converse: &Converse, prompt: &str) -> Result<(), String> {
    let mut messages = json!([{ "role": "user", "content": [{ "text": prompt }] }]);
    let result = converse.run(&mut messages);
    match transcript::save(Path::new("."), &messages, 0) {
        Ok(path) => eprintln!("transcript: {}", path.display()),
        Err(e) => eprintln!("could not save transcript: {e}"),
    }
    result.map(|turn| {
        if !turn.reply.is_empty() {
            println!("{}", turn.reply);
        }
    })
}

/// Server entry: the user's words go on history verbatim, converse runs, the
/// exchange archives to `<dir>/history/` — even when the run fails.
pub fn chat(
    converse: &Converse,
    messages: &mut Value,
    user_text: &str,
    dir: &Path,
) -> Result<Turn, String> {
    let start = messages.as_array().map_or(0, |m| m.len());
    messages
        .as_array_mut()
        .unwrap()
        .push(json!({ "role": "user", "content": [{ "text": user_text }] }));
    let result = converse.run(messages);
    if let Err(e) = transcript::save(dir, messages, start) {
        eprintln!("could not save transcript: {e}");
    }
    result
}
