# errand

An agent that learns, remembers and runs errands. One `errand` tool that runs real shell commands, conversations persisted as files — and any model API behind a bearer key: Amazon Bedrock Converse by default, any OpenAI-compatible endpoint with `ERRAND_API=openai`. Two binaries: `errand` (CLI) and `errand-server` (HTTP).

## Setup

For a prebuilt CLI, choose the [v0.1.1 release](https://github.com/openwork-africa/errand/releases/tag/v0.1.1) archive for Linux x86_64 (glibc 2.35+) or Apple Silicon. Verify it before installing.

```sh
set -e
archive=errand-linux-x86_64.tar.gz  # Apple Silicon uses errand-macos-arm64.tar.gz
base=https://github.com/openwork-africa/errand/releases/download/v0.1.1
curl -fsSLO "$base/$archive"
curl -fsSLO "$base/$archive.sha256"
shasum -a 256 -c "$archive.sha256"
mkdir -p "$HOME/.local/bin"
tar -xzf "$archive" -C "$HOME/.local/bin" errand
"$HOME/.local/bin/errand" --version
```

### Build from source

**Requirements** — Rust, and an API key for your model provider.

```sh
cp .env.example .env          # then put your key in .env
# ERRAND_API_KEY=...          # OPENAI_API_KEY / AWS_BEARER_TOKEN_BEDROCK also read

cargo build --release
```

The key can also come from the environment (`export ERRAND_API_KEY=…`) or a file you point to with `ERRAND_ENV_FILE`.

```sh
# OpenAI or any compatible factory instead of Bedrock
export ERRAND_API=openai
export ERRAND_BASE_URL=https://api.openai.com/v1   # or your factory's URL
export ERRAND_MODEL=gpt-5.2
```

## Run it

```sh
# CLI — one prompt, in the current directory
errand "what is in this folder"

# server — HTTP agent rooted at --dir (its workspace)
mkdir -p workspace
errand-server --dir workspace --port 7700
```

```sh
curl -X POST localhost:7700/chat \
  -H 'content-type: application/json' \
  -d '{"to":"alice","message":"remember that my favorite color is blue"}'
# → {"id":"tx_…","reply":"…","thoughts":[…],"ms":…}
```

`to` names the person the conversation belongs to — `alice` gets `workspace/agents/alice/`. Omit it for the shared default conversation.

### One exchange with caller-managed history

Set your provider environment as above. Supply the entire conversation, including the final user request, as one JSON object on stdin (8 MiB maximum).

```sh
errand --messages-stdin --model "$ERRAND_MODEL" <<'JSON'
{"system":"Keep it brief.","messages":[{"role":"user","content":[{"text":"What is a leap year?"}]}]}
JSON
```

`system` is optional and stays separate. Each `user` or `assistant` message needs one or more non-empty text blocks. Success prints one JSON line such as `{"reply":"A year with an extra day.","usage":{"input":21,"output":7}}`. Token counts sum all model calls and default to zero when unavailable. Failures exit nonzero with a brief diagnostic on stderr. Errand writes no transcript in this mode.

Shell access defaults to off. Only a trusted caller should set `"allowShell":true` at the top level. This grants unrestricted `bash` access, including readable files. The child shell does not inherit provider key variables. Keep credentials outside its workspace.

Run `cargo test --locked` to verify the CLI against local mock providers without a real API key.

### Apps

```sh
cd platform/web && npm install && npm run dev     # chat UI on :5173
cd platform/mac && swift run ErrandMac            # native macOS chat app
python3 -m http.server 7780 -d platform/landing   # the anatomy page
```

## How it works

- **Learn — the watcher** scans `agents/*/*/inbox/` every 250 ms. A filed message is something new it noticed: it queues it, a dispatcher routes each file to its transaction's own worker, and the worker runs the errand. Any process can drop a `.json` file into an inbox — no HTTP needed. Transactions run in parallel; files inside one transaction stay in order.
- **Remember — `messages[]`** each transaction's Converse history lives at `agents/<handle>/tx_…/messages.json`, so conversations survive restarts and follow-ups continue where they left off.
- **Run — converse** one POST per turn to the model API; if the model calls `errand`, the command runs in the workspace and the result goes back as the next message, until the model replies with plain text. The wire format is Converse or OpenAI chat-completions — history on disk stays Converse-shaped either way.

### The workspace

```
<workspace>/
├── history/                     CLI transcripts
└── agents/
    └── <handle>/                one folder per person
        └── tx_<stamp>/          a transaction = one conversation
            ├── inbox/<seq>.json filed messages — the watcher's queue
            ├── out/<seq>.json   replies, paired to inbox names
            ├── messages.json    the transaction's Converse history
            └── history/<ts>.md  flattened transcripts
```

Transactions follow the OpenAI Responses API model: every `POST /chat` returns an `id`; pass it back as `previous_response_id` to continue the same transaction — no id, a new `tx_…` folder.

## API

| route | does |
|---|---|
| `POST /chat` | `{to?, message, previous_response_id?}` → `{id, reply, thoughts, ms}` — or `202 {id, status:"pending"}` when the watcher is busy |
| `GET /chat?to=<h>&id=<tx>` | latest reply of a transaction, or `{status:"pending"}` |
| `GET /messages` | shared default conversation |
| `GET /messages?to=<h>&id=<tx>` | a transaction's history |
| `DELETE /chat` | reset the shared default conversation |
| `DELETE /chat?to=<h>` | remove `agents/<h>/` entirely |
| `GET /v1/models`, `POST /v1/chat/completions` | OpenAI-compatible surface (stateless — no transactions) |

All responses carry `Access-Control-Allow-Origin: *`. The server binds `127.0.0.1` on purpose — `errand` runs unrestricted shell commands, so it is trusted-local only. Every interaction boundary logs its time (`{ms}ms` on stderr; `ms` rides on each reply).

## Configuration

| variable | default | controls |
|---|---|---|
| `ERRAND_API_KEY` | — | model API key, bearer token (required) — `OPENAI_API_KEY` / `AWS_BEARER_TOKEN_BEDROCK` are read too |
| `ERRAND_API` | `bedrock` | wire format: `bedrock` (Converse) or `openai` (chat-completions) |
| `ERRAND_BASE_URL` | provider's | API base URL — `bedrock-runtime.<region>` or `https://api.openai.com/v1` |
| `ERRAND_ENV_FILE` | `./.env` | env file to read the key from |
| `ERRAND_MODEL` | `us.amazon.ergo-1.0` | model id (`--model` flag too) |
| `ERRAND_REGION` | `us-east-1` | Bedrock region (`AWS_REGION` read too) |
| `ERRAND_MAX_TOKENS` | `8192` | `inferenceConfig.maxTokens` |
| `ERRAND_MAX_TURNS` | `25` | fuse on the run loop |
| `ERRAND_MAX_OUTPUT_CHARS` | `30000` | tail cap on errand output fed back |
| `ERRAND_PORT` | `7700` | server port (`--port` flag wins) |
| `ERRAND_API_URL` | `http://127.0.0.1:7700` | server the mac app talks to |
| `VITE_API_URL` | `http://127.0.0.1:7700` | server the web app talks to |

## Notes

- `platform/landing/fonts/` is gitignored — the Sandor webfonts are licensed; drop your own WOFF2 files there to get the designed type, otherwise the page falls back gracefully.
- `errand` executes shell commands with no sandboxing. Point `--dir` at a folder you are comfortable with the agent owning.
