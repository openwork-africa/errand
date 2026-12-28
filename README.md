# errand

An agent that learns, remembers and runs errands. Rust + Amazon Bedrock Converse, one `errand` tool that runs real shell commands, conversations persisted as files. Two binaries: `errand` (CLI) and `errand-server` (HTTP).

## Setup

**Requirements** — Rust, and an Amazon Bedrock API key (bearer token).

```sh
cp .env.example .env          # then put your key in .env
# AWS_BEARER_TOKEN_BEDROCK=...

cargo build --release
```

The token can also come from the environment (`export AWS_BEARER_TOKEN_BEDROCK=…`) or a file you point to with `ERRAND_ENV_FILE`.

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

### Apps

```sh
cd platform/web && npm install && npm run dev     # chat UI on :5173
cd platform/mac && swift run ErrandMac            # native macOS chat app
python3 -m http.server 7780 -d platform/landing   # the anatomy page
```

## How it works

- **Learn — the watcher** scans `agents/*/*/inbox/` every 250 ms. A filed message is something new it noticed: it queues it, a dispatcher routes each file to its transaction's own worker, and the worker runs the errand. Any process can drop a `.json` file into an inbox — no HTTP needed. Transactions run in parallel; files inside one transaction stay in order.
- **Remember — `messages[]`** each transaction's Converse history lives at `agents/<handle>/tx_…/messages.json`, so conversations survive restarts and follow-ups continue where they left off.
- **Run — converse** one POST per turn to Amazon Bedrock Converse; if the model calls `errand`, the command runs in the workspace and the result goes back as the next message, until the model replies with plain text.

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
| `AWS_BEARER_TOKEN_BEDROCK` | — | Bedrock bearer token (required) |
| `ERRAND_ENV_FILE` | `./.env` | env file to read the token from |
| `ERRAND_MODEL` | `us.amazon.ergo-1.0` | Converse model id (`--model` flag too) |
| `ERRAND_REGION` | `us-east-1` | endpoint region (`AWS_REGION` read too) |
| `ERRAND_MAX_TOKENS` | `8192` | `inferenceConfig.maxTokens` |
| `ERRAND_MAX_TURNS` | `25` | fuse on the run loop |
| `ERRAND_MAX_OUTPUT_CHARS` | `30000` | tail cap on errand output fed back |
| `ERRAND_PORT` | `7700` | server port (`--port` flag wins) |
| `ERRAND_API_URL` | `http://127.0.0.1:7700` | server the mac app talks to |
| `VITE_API_URL` | `http://127.0.0.1:7700` | server the web app talks to |

## Notes

- `platform/landing/fonts/` is gitignored — the Sandor webfonts are licensed; drop your own WOFF2 files there to get the designed type, otherwise the page falls back gracefully.
- `errand` executes shell commands with no sandboxing. Point `--dir` at a folder you are comfortable with the agent owning.
