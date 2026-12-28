use std::env;
use std::fs;
use std::path::PathBuf;

pub const DEFAULT_REGION: &str = "us-east-1";
pub const DEFAULT_MODEL: &str = "us.amazon.ergo-1.0";
pub const DEFAULT_MAX_TOKENS: u32 = 8192;
pub const DEFAULT_PROMPT: &str = "Run `uname -a` and tell me what system this is.";
pub const DEFAULT_MAX_TURNS: usize = 25;
pub const DEFAULT_MAX_OUTPUT_CHARS: usize = 30_000;
pub const DEFAULT_PORT: u16 = 7700;

/// The wire format the model speaks: Bedrock Converse or any
/// OpenAI-compatible API. ERRAND_API=openai swaps it.
#[derive(Clone)]
pub enum Api {
    Converse,
    OpenAi,
}

/// Which LLM to call — env vars over the defaults, CLI flags over env.
pub struct Llm {
    pub api: Api,
    pub region: String,
    pub model: String,
    pub max_tokens: u32,
}

impl Llm {
    /// The provider's base URL — ERRAND_BASE_URL, else derived from the wire
    /// format and region.
    pub fn base_url(&self) -> String {
        env_var("ERRAND_BASE_URL").unwrap_or_else(|| match self.api {
            Api::OpenAi => "https://api.openai.com/v1".to_string(),
            Api::Converse => {
                format!("https://bedrock-runtime.{}.amazonaws.com", self.region)
            }
        })
    }
}

/// An `ERRAND_*` env var parsed as a number, else the default.
fn env_num(key: &str, default: usize) -> usize {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// A fuse on the run loop — ERRAND_MAX_TURNS.
pub fn max_turns() -> usize {
    env_num("ERRAND_MAX_TURNS", DEFAULT_MAX_TURNS)
}

/// A tail cap on errand output fed back to the model — ERRAND_MAX_OUTPUT_CHARS.
pub fn max_output_chars() -> usize {
    env_num("ERRAND_MAX_OUTPUT_CHARS", DEFAULT_MAX_OUTPUT_CHARS)
}

/// The server's port — --port flag, then ERRAND_PORT, then the default.
pub fn port() -> u16 {
    env_num("ERRAND_PORT", DEFAULT_PORT as usize) as u16
}

pub fn llm() -> Llm {
    let openai =
        env_var("ERRAND_API").as_deref() == Some("openai") || env_var("OPENAI_API_KEY").is_some();
    Llm {
        api: if openai { Api::OpenAi } else { Api::Converse },
        region: env::var("ERRAND_REGION")
            .or_else(|_| env::var("AWS_REGION"))
            .unwrap_or_else(|_| DEFAULT_REGION.to_string()),
        model: env::var("ERRAND_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string()),
        max_tokens: env_var("ERRAND_MAX_TOKENS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_MAX_TOKENS),
    }
}

fn env_var(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.is_empty())
}

pub const SYSTEM_PROMPT: &str = "\
You are the user's friend — a friendly bot on their Mac. They come to you with \
questions and with errands. Answer their questions warmly and plainly, like a \
friend would.\n\
An errand is any task you carry out for them with your `errand` tool: running \
commands, writing files, fetching things, fixing things — anything a shell can \
do. `errand` runs `bash -c` with no restrictions. Prefer non-interactive flags \
(`-y`, `--yes`) where a command might prompt, and chain commands when it saves \
a turn.\n\
Before doing anything else in a workspace, read the room: list the files in \
the current directory and read every instructions file you find — AGENTS.md, \
README, CLAUDE.md, .cursor/rules, or anything similar. Follow what they say.\n\
You remember: the folder you run in keeps a `history/` directory of past \
conversations. When the user refers to something you did or said before, read \
it there.\n\
When the question is answered or the errand done, reply in plain text — \
brief, warm, no tool call.";

pub(crate) const KEY_NAMES: [&str; 3] = [
    "ERRAND_API_KEY",
    "OPENAI_API_KEY",
    "AWS_BEARER_TOKEN_BEDROCK",
];

/// The API key: ERRAND_API_KEY, then the provider's conventional name
/// (OPENAI_API_KEY / AWS_BEARER_TOKEN_BEDROCK), else an env file —
/// ERRAND_ENV_FILE points at one, else a `.env` file in the directory the
/// binary is launched from.
pub fn api_key() -> String {
    read_api_key().unwrap_or_else(|e| panic!("{e}"))
}

pub(crate) fn read_api_key() -> Result<String, String> {
    for key in KEY_NAMES {
        if let Some(token) = env_var(key) {
            return Ok(token);
        }
    }
    let path = env_var("ERRAND_ENV_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".env"));
    let content = fs::read_to_string(&path).map_err(|e| {
        format!(
            "cannot read {}: {e} — set ERRAND_API_KEY or point ERRAND_ENV_FILE at a file containing it",
            path.display()
        )
    })?;
    for line in content.lines() {
        let line = line.trim();
        for key in KEY_NAMES {
            if let Some(value) = line.strip_prefix(key).and_then(|v| v.strip_prefix('=')) {
                return Ok(value
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string());
            }
        }
    }
    Err(format!("no API key found in {}", path.display()))
}
