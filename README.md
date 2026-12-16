# Anyrouter Rust gateway

Backend-only AI gateway for Cloudflare Workers, built with Rust and `workers-rs`.
Clients use a gateway key and a model alias; the gateway selects a provider,
translates protocols when necessary, and tries ordered fallbacks before output.

## Supported HTTP APIs

| Route | Behavior |
| --- | --- |
| `POST /v1/chat/completions` | OpenAI Chat, JSON and SSE |
| `POST /v1/messages` | Anthropic Messages, JSON and SSE |
| `POST /v1/responses` | OpenAI Responses, JSON and SSE |
| `POST /v1/messages/count_tokens` | Local estimate, not a model tokenizer |
| `GET /v1/models` | Configured models, aliases, combos, capability filters |
| `POST /v1/webfetch` | Firecrawl scrape |
| `POST /v1/websearch` | Tavily → Brave → Firecrawl search |
| `/admin/*` | JSON configuration management, provider test and model discovery |
| `GET /health` | Public liveness check |
| `GET /agent-setup/:agent` | Public client setup snippets |
| `GET /skills/anyrouter-webfetch` | Public installable skill text; `/SKILL.md` also works |

All routes support CORS. AI/web APIs accept `Authorization: Bearer …` or
`x-api-key`; conflicting credentials are rejected. Admin uses the separate
`ADMIN_KEY` Worker secret. Use gateway credentials in clients, never provider keys.

## Local setup

Requirements: current stable Rust (2024 edition), Node.js 22.12+, npm, and
`worker-build` 0.9.0 (the builder used for this project).

```sh
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.9.0 --locked
npm ci
```

1. Copy `.dev.vars.example` to `.dev.vars`; fill in local secret values.
2. Copy `examples/config.json` to `config.local.json`. Replace `YOUR_MODEL_ID`
   with an actual model on your account. Configuration contains **binding names**,
   not credential values. Set tools/vision/context only from verified metadata.
3. Seed local KV and run the Worker:

```sh
npx wrangler kv key put config --binding CONFIG --local --path config.local.json
npm run dev
```

The local URL is normally `http://localhost:8787`. Wrangler runs the Rust build
from `wrangler.toml`. Local KV and secrets are independent of deployed resources.

## Deploy

```sh
npx wrangler login
npx wrangler kv namespace create CONFIG
```

Put the returned namespace ID in `wrangler.toml`, replacing
`REPLACE_WITH_KV_NAMESPACE_ID`. Then seed **remote** configuration:

```sh
npx wrangler kv key put config --binding CONFIG --remote --path config.local.json
```

For the first deployment, create a protected JSON file outside the project with
`ADMIN_KEY`, `GATEWAY_KEY`, and the provider secret names referenced by your config.
Each value is the actual credential. Deploy code and secrets together:

```sh
npm run deploy -- --secrets-file /absolute/path/to/secrets.json
```

Later deployments use `npm run deploy`. For rotations, use interactive
`npx wrangler secret put NAME` (this immediately deploys a new version).
Optional web tools need `FIRECRAWL_API_KEY`, `TAVILY_API_KEY`, and/or `BRAVE_API_KEY`.
Firecrawl is required for scraping and for the final search fallback.

Check `GET /health`, then authenticated `/v1/models` and a small generation.
`health` alone does not verify KV, secrets, or providers.

## Requests

Shell examples assume `BASE_URL`, `ANYROUTER_API_KEY`, and `ADMIN_KEY` are set in
your environment. On Windows PowerShell use `curl.exe` and its shell quoting.

```sh
curl -sS "$BASE_URL/v1/models?tools=true&sort=context" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY"

curl -N "$BASE_URL/v1/chat/completions" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"default","messages":[{"role":"user","content":"Hello"}],"stream":true}'

curl -sS "$BASE_URL/v1/messages" \
  -H "x-api-key: $ANYROUTER_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"default","max_tokens":256,"messages":[{"role":"user","content":"Hello"}]}'

curl -sS "$BASE_URL/v1/responses" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"default","input":"Hello"}'

curl -sS "$BASE_URL/v1/webfetch" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" -H 'Content-Type: application/json' \
  -d '{"url":"https://example.com","formats":["markdown"],"onlyMainContent":true}'
```

`/v1/models` filters: `provider`, `status=ok|failing`, `tier=free|paid|unknown`,
`kind=model|alias|combo`, `tools`, `vision`, `imageGen`, and `min_context`.
Sorting: `sort=name|context|status` and `order=desc` (context defaults descending).
Unknown capability metadata is returned as null. Tool/vision requests require
explicit support; unknown context does not disqualify a model.

## Configuration and routing

`CONFIG` KV holds one JSON document under key `config`; see
[`examples/config.json`](examples/config.json). Unknown configuration fields are
rejected. Provider base URLs include the API prefix (for example `/v1`).

Provider types:

- `openai_compat` / `custom_openai`: Chat Completions upstream.
- `openai_responses`: Responses upstream, including native stateful input.
- `anthropic` / `custom_claude`: Anthropic Messages upstream.
- `gemini`: Gemini upstream; use a base such as
  `https://generativelanguage.googleapis.com/v1beta`.
- `antigravity`: Gemini-shaped internal API with OAuth refresh; configure its
  `oauth` object (`token_url`, `client_id_secret`, optional `client_secret_secret`,
  `refresh_token_secret`, `project`). These secret fields name Worker bindings.
  Refreshed access tokens are cached per isolate; rotated refresh tokens are not
  persisted automatically.

Multiple provider `keys` rotate round-robin. A 429 cools the selected key;
three 5xx/network failures open a provider breaker for 30 seconds. Session IDs
(`x-anyrouter-session-id`, max 256 bytes) prefer the last successful provider for
10 minutes. State and rate limits are per isolate, not global quotas.

Direct model names are `provider-id/upstream-model-id`. Aliases map a name to a
target; combos map a name to an ordered array of targets. For example:

```json
{
  "aliases": { "fast": "primary/model-a" },
  "combos": { "default": ["fast", "backup/model-b"] }
}
```

Targets must exist. Cycles, depth above 8, more than 8 distinct fallback targets,
or expansion above 256 references are rejected. At most 8 upstream generation
attempts occur. Ordinary 4xx errors stop routing; 429 and 5xx can fall back before
output. Once SSE begins, errors end that stream; they do not retry another provider
or emit a successful `[DONE]`. Idle upstream streams receive 15-second comments.

`allowed_models` permits requested aliases/combos or resolved direct names; an
empty list allows all configured models. Each gateway key has `enabled`,
`rate_limit` (requests/minute), and `token_saver` policy.

Custom headers use `custom_headers`, for example
`{"x-vendor-token":"secret:VENDOR_TOKEN"}`. Standard authentication and hop-by-hop
headers are reserved. Credentials belong in Worker secrets.

## Admin API

Use Bearer `ADMIN_KEY`. CRUD collections are `providers`, nested
`providers/:id/keys`, and `gateway-keys`:

- `GET /admin/providers` or `/admin/providers/:id`
- `POST /admin/providers` to create
- `PUT` / `PATCH` / `DELETE /admin/providers/:id` to change/remove
- `GET /admin/aliases` / `/admin/combos`; `PUT` / `DELETE` their `/:name`
- `GET /admin/export`; `POST /admin/import` with a full config document
- `POST /admin/providers/:id/test` with `{}`
- `POST /admin/providers/:id/sync-models` with
  `{"only_free":false,"exclude":[]}`

GET responses carry `x-config-version`. Send that value on mutations to reject
stale versions in the serving isolate. Admin collection reads include secret
binding names and a masking marker; export contains the original config document.
Export/import never includes secret values.

```sh
curl -sS "$BASE_URL/admin/export" -H "Authorization: Bearer $ADMIN_KEY" > backup.json
curl -sS "$BASE_URL/admin/import" -H "Authorization: Bearer $ADMIN_KEY" \
  -H 'Content-Type: application/json' --data-binary @config.local.json
```

Config is cached for 45 seconds per isolate; KV propagation is eventually
consistent. Admin writes are serialized only inside one isolate. Use one admin
writer and space mutations at least a second apart (KV's same-key write limit).
The version header is not a global compare-and-swap or transaction.

## Web tools and Token Saver

`search:"auto"` on a non-streaming generation adds gateway `web_search` and
`web_fetch` functions, executes up to 3 rounds with at most 3 calls per round,
and sends results back to the selected provider. A mixed batch with client-owned
tools returns to the client. `search:"off"` disables injection. Native search is
not implemented. Web results are uncached and each tool result is capped at
24,000 bytes. Treat page content as untrusted data.

Token Saver compresses plain-text tool results above 16 KiB, retaining an 8 KiB
head and 4 KiB tail. JSON documents, diffs, PEM and recognizable opaque content
are preserved. It does not compress user messages. Set `x-anyrouter-no-compress: 1`
to opt out per request, or disable `token_saver` on the gateway key. This is a
conservative bounded implementation, not upstream's full adaptive compressor.

## Client and agent setup

Fetch `/agent-setup/openclaw`, `/agent-setup/hermes`, `/agent-setup/claude-code`,
`/agent-setup/codex`, `/agent-setup/cursor`, or `/agent-setup/cline` for snippets.
Replace placeholders with your gateway key and an allowed model alias.

- **Claude Code:** `ANTHROPIC_BASE_URL` is the gateway origin, without `/v1`;
  set `ANTHROPIC_API_KEY` and `ANTHROPIC_MODEL`. Avoid conflicting
  `ANTHROPIC_AUTH_TOKEN` credentials.
- **Codex:** configure the returned provider block with `wire_api = "responses"`
  and set `ANYROUTER_API_KEY` in the environment.
- **Cursor/Cline:** OpenAI-compatible provider, base URL ending in `/v1`.
- **OpenClaw/Hermes:** use the returned provider/environment template; check
  field support against the installed client version.
- **WebFetch skill:** save `/skills/anyrouter-webfetch/SKILL.md` into the client's
  `skills/anyrouter-webfetch/SKILL.md` directory. It uses the same gateway key.

## Resource bounds and verification

- Authenticate before reading AI/web request bodies.
- 1 MiB maximum body; 256 KiB maximum for protocol translation, count estimation,
  or automatic search. Matching native protocols preserve raw request fields.
- At most 4 active body/generation operations per isolate, including streams;
  only one body of 768 KiB or more (unknown-length bodies reserve that slot).
- JSON generation responses: 4 MiB; SSE frame: 256 KiB; incoming SSE chunk:
  1 MiB; retained translated output/tool arguments: 1 MiB.
- No KV writes for generation, cooldown, rate limits, or OAuth token caching.
- 30-second upstream header and first-stream-event deadlines; 15-second
  external web/OAuth header deadlines. Body transfer is pull-driven.

Cloudflare currently documents Free limits of 10 ms CPU/request, 128 MB/isolate,
50 subrequests/request and 100,000 requests/day. These bounds reduce resource
exposure; **production Free-plan CPU compliance has not been measured**.
Large JSON translation and long Responses aggregation need real workload profiling.

```sh
cargo fmt --check
cargo test
cargo check --target wasm32-unknown-unknown
worker-build --release
npm run test:runtime
npm run deploy -- --dry-run
```

The workerd suite loads compiled WASM with KV and a mock upstream. It checks auth,
CORS, native fields, HTTP/SSE fallback, translation, malformed upstream handling,
admin mutations, large bodies, and heartbeat behavior. It requires no live secrets.

## Compatibility scope

This is a backend port of the core gateway flow, not full feature parity with the
TypeScript reference at `7ae81451ccf7a4c4f33e692a4b854c551540b607`.
There is no dashboard, D1 usage/billing ledger, embeddings/images endpoint, MCP,
proxy transport, provider-specific endpoint recovery, or weighted/fastest/cheapest
routing. Providers requiring specialized session headers or forced upstream
streaming need dedicated handling. Cross-protocol translation supports common
text, images, reasoning, and function tools; provider-specific fields are preserved
only on matching native paths. Stateful Responses input requires
`openai_responses`; translation rejects `previous_response_id`.

Live provider credentials, OAuth accounts, deployed KV consistency, client
disconnect behavior, and production CPU/memory limits require deployment testing.

References: [Workers limits](https://developers.cloudflare.com/workers/platform/limits/),
[KV limits](https://developers.cloudflare.com/kv/platform/limits/),
[Worker secrets](https://developers.cloudflare.com/workers/configuration/secrets/).
