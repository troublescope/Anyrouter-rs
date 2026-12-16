# Anyrouter Rust gateway

Backend-only AI gateway for Cloudflare Workers, built with Rust and `workers-rs`.
Clients use a gateway key and a model alias; the gateway selects a provider,
translates protocols when necessary, and tries ordered fallbacks before output.

## Supported HTTP APIs

| Route | Behavior |
| --- | --- |
| `POST /v1/chat/completions` | OpenAI Chat, JSON and SSE |
| `POST /v1/completions` | Legacy text completion, JSON and SSE |
| `POST /v1/embeddings` | OpenAI Embeddings pass-through (`openai_compat` only) |
| `POST /v1/images/generations` | OpenAI Images pass-through (`openai_compat` only) |
| `POST /v1/messages` | Anthropic Messages, JSON and SSE |
| `POST /v1/responses` | OpenAI Responses, JSON and SSE |
| `POST /v1/messages/count_tokens` | Local estimate, not a model tokenizer |
| `GET /v1/models` | Configured models, aliases, combos, capability filters |
| `POST /v1/webfetch` | Firecrawl scrape |
| `POST /v1/websearch` | Tavily → Brave → Firecrawl search |
| `/admin/*` | JSON configuration management, provider test and model discovery |
| `GET /admin/ui` | Public static admin page for provider and gateway keys; no auth, no D1/KV access on load |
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
3. Apply the local D1 migration, seed local KV, and run the Worker:

```sh
npx wrangler d1 migrations apply DB --local
npx wrangler kv key put config --binding CONFIG --local --path config.local.json
npm run dev
```

The local URL is normally `http://localhost:8787`. Wrangler runs the Rust build
from `wrangler.toml`. Local KV, D1, and secrets are independent of deployed resources.

## Deploy

```sh
npx wrangler login
npx wrangler kv namespace create CONFIG
npx wrangler d1 create anyrouter-rs --binding DB
npx wrangler d1 migrations apply DB --remote
```

Put the returned KV/D1 IDs in `wrangler.toml`, replacing the placeholders. Then
seed **remote** configuration:

```sh
npx wrangler kv key put config --binding CONFIG --remote --path config.local.json
```

For the first deployment, supply `ADMIN_KEY` and the provider secrets your config
references; to manage gateway client keys from the admin API/UI you do not need
to set `GATEWAY_KEY` or run `wrangler secret put` for each client key. If you use
admin-managed encrypted provider keys, also supply `ENCRYPTION_KEY`. Create a
protected JSON file outside the project with those values (each value is the
actual credential) and deploy code and secrets together:

```sh
npm run deploy -- --secrets-file /absolute/path/to/secrets.json
```

Alternatively bootstrap with only `ADMIN_KEY` and `ENCRYPTION_KEY` via `wrangler`,
then create gateway client keys in `/admin/ui` or through
`POST /admin/gateway-keys`. `GATEWAY_KEY` remains an optional bootstrap/fallback
secret: when set, its config policy still authenticates; when unset, D1 gateway
keys alone are sufficient. Later deployments use `npm run deploy`. For rotations,
use interactive `npx wrangler secret put NAME` (this immediately deploys a new version).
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

curl -sS "$BASE_URL/v1/completions" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"default","prompt":"Hello"}'

curl -sS "$BASE_URL/v1/embeddings" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"openai/embed-model","input":"Hello"}'

curl -sS "$BASE_URL/v1/images/generations" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"openai/image-model","prompt":"A cat"}'

curl -sS "$BASE_URL/v1/webfetch" \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" -H 'Content-Type: application/json' \
  -d '{"url":"https://example.com","formats":["markdown"],"onlyMainContent":true}'
```

`/v1/models` filters: `provider`, `status=ok|failing`, `tier=free|paid|unknown`,
`kind=model|alias|combo`, `tools`, `vision`, `imageGen`, `embeddings`, and `min_context`.
Sorting: `sort=name|context|status` and `order=desc` (context defaults descending).
Unknown capability metadata is returned as null. Tool/vision requests require
explicit support; unknown context does not disqualify a model.

### Legacy completions, embeddings, and images

`POST /v1/completions` accepts a string `prompt` only; array prompts are
rejected with an OpenAI-style `invalid_request_error`. For `openai_compat` /
`custom_openai` providers the request is passed through with only `model`
rewritten (and the provider base URL applied). For chat-only providers
(Anthropic, Gemini, Antigravity, OpenAI Responses) the prompt becomes a single
user message through the existing chat translation path, and the reply is
converted back to `choices[].text`, `finish_reason`, and `usage`. Reasoning
text has no legacy channel and is dropped; a `tool_calls` finish becomes
`stop`. Streaming emits `text_completion` chunks, a usage chunk when the
upstream reports usage, and ends with `data: [DONE]`. `echo=true`,
`logprobs` (other than `null`/`0`), `best_of` (other than `null`/`1`), and a
non-empty `suffix` are rejected explicitly; the default values
(`echo:false`, `logprobs:null`, `best_of:1`, `suffix:null`) are accepted.
`n>1` works only on the native pass-through path and is rejected for
translated providers. All completions requests use the same authentication,
body limiter, `allowed_models`, rate limit, and fallback-before-output rules
as the other generation routes (translated requests keep the 256 KiB bound).
Gateway `search:"auto"` is not supported on this route.

`POST /v1/embeddings` and `POST /v1/images/generations` are pass-through to
`openai_compat` / `custom_openai` providers whose model is marked
`"capabilities":{"embeddings":true}` or `"capabilities":{"imageGen":true}`.
Unmarked models and non-OpenAI-compatible providers return `503`. Streaming
requests are rejected; responses are JSON under the same 4 MiB bound as other
JSON generation responses.

## Configuration and routing

`CONFIG` KV holds the configuration JSON document under key `config`; see
[`examples/config.json`](examples/config.json). Unknown configuration fields are
rejected. Provider base URLs include the API prefix (for example `/v1`).

Provider types:

- `openai_compat` / `custom_openai`: Chat Completions upstream; also serves
  `/v1/completions`, `/v1/embeddings`, and `/v1/images/generations` pass-through.
- `openai_responses`: Responses upstream, including native stateful input.
- `anthropic` / `custom_claude`: Anthropic Messages upstream.
- `gemini`: Gemini upstream; use a base such as
  `https://generativelanguage.googleapis.com/v1beta`.
- `antigravity`: Gemini-shaped internal API with OAuth refresh; configure its
  `oauth` object (`token_url`, `client_id_secret`, optional `client_secret_secret`,
  `refresh_token_secret`, `project`). These secret fields name Worker bindings.
  Refreshed access tokens are cached per isolate; rotated refresh tokens are not
  persisted automatically.
- `xingchi`: Responses upstream (`https://api.xingchiapi.com/v1`) with
  `store:false` forced and an `opencode/` User-Agent for its client whitelist.
  Requests go through translation (256 KiB bound), so `previous_response_id`
  is rejected instead of forwarded.
- `jarvis`: Responses upstream (`https://jarvisai.to/v1`) that rejects
  non-streaming requests; the gateway always streams upstream and collects
  the stream back into JSON for non-streaming clients.
- `agentrouter`: `https://agentrouter.org/v1` with Codex-shaped
  `User-Agent`/`originator` headers. GPT/Codex/o-series models use the
  Responses endpoint, others Chat Completions.
- `freepi`: Chat Completions upstream (`https://api.freepi.ai`, `/v1` is added
  for completions) with CLI-shaped `x-session-id` (stable per provider for
  24 h), `x-turn-id`, and `x-client-version` headers. A `concurrent_session`
  rejection resets the session via `POST /session/reset`. The ad-token and
  cost-experiment refresh flows of the TS adapter are not implemented;
  completions proceed without them.

OpenAI-compatible presets are just `openai_compat` instances with these base
URLs: `openai` `https://api.openai.com/v1`, `openrouter`
`https://openrouter.ai/api/v1`, `opencode` `https://opencode.ai/zen/v1`,
`fortytwo` `https://api.fortytwo.network/v1`, `megaseek`
`https://api.megaseek.dev/v1`, `nvidia` `https://integrate.api.nvidia.com/v1`,
`numes` `https://api.numes.ai/api/v1`, `pirouter` `https://api.pirouter.ai/v1`.

For `openai_compat`, `custom_openai`, `xingchi`, and `agentrouter` providers, a
400/404 whose body hints at the alternate endpoint (Chat Completions vs
Responses) is learned per isolate for that provider+model and the request is
replayed once against the other endpoint. The preference is memory-only
(per-isolate, like the rest of routing state) and is not persisted to KV.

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

Combo routing is `ordered` by default (the order above). A combo may set
`"combo_strategies":{"<combo>":"round_robin"}` to rotate the starting target
per request while keeping the rotated fallback order; an alias pointing at the
combo uses the combo's strategy, and session stickiness still takes precedence.
The counter is per isolate in memory only — no KV writes and no cross-isolate
synchronization — and resets when the isolate recycles:

```json
{
  "combos": { "default": ["fast", "backup/model-b"] },
  "combo_strategies": { "default": "round_robin" }
}
```

`allowed_models` permits requested aliases/combos or resolved direct names; an
empty list allows all configured models. Each gateway key has `enabled`,
`rate_limit` (requests/minute), and `token_saver` policy.

Custom headers use `custom_headers`, for example
`{"x-vendor-token":"secret:VENDOR_TOKEN"}`. Standard authentication and hop-by-hop
headers are reserved. Credentials belong in Worker secrets or the encrypted
provider-key store below.

## Admin API

Use Bearer `ADMIN_KEY`. Config CRUD collections are `providers`, nested
`providers/:id/keys`, and `gateway-policies` (the gateway key policy entries in
KV config):

- `GET /admin/providers` or `/admin/providers/:id`
- `POST /admin/providers` to create
- `PUT` / `PATCH` / `DELETE /admin/providers/:id` to change/remove
- `GET /admin/gateway-policies` or `/admin/gateway-policies/:id`;
  `PUT` / `PATCH` / `DELETE` to manage policy entries in KV config
- `GET /admin/aliases` / `/admin/combos`; `PUT` / `DELETE` their `/:name`
- `GET /admin/combo-strategies` / `/admin/combo-strategies/:name`;
  `PUT` / `DELETE` `/admin/combo-strategies/:name` (deleting a combo also
  removes its strategy)
- `GET /admin/export`; `POST /admin/import` with a full config document
- `POST /admin/providers/:id/test` with `{}`
- `POST /admin/providers/:id/sync-models` with
  `{"only_free":false,"exclude":[]}`; disabled models (`"enabled":false`) keep
  their disabled state across syncs. Models default to enabled and can be
  toggled through `PATCH /admin/providers/:id` with a `models` array; disabled
  models are hidden from `/v1/models` and cannot be routed.

### Admin-managed gateway client keys

Client gateway keys live in D1 (`migrations/0002_gateway_keys.sql`) and are
managed independently of KV config and `wrangler secret put`:

- `POST /admin/gateway-keys` with `{"label":"client","policy":"main","expires_at":null}`
  creates an enabled key and returns `201` with the plaintext `key` **once**.
  `expires_at` is optional and accepts null, epoch seconds/milliseconds, or an
  ISO-8601 timestamp. `policy` must name an existing `gateway_keys[].id` policy
  in config (it supplies `rate_limit`, `allowed_models`, and `token_saver`).
- `GET /admin/gateway-keys` lists `id`, `label`, `prefix`, `policy`, `enabled`,
  `expires_at`, and `created_at`; it never returns the hash or plaintext.
- `PATCH /admin/gateway-keys/:id` toggles `enabled` and/or changes `policy` or
  `expires_at` (send `null` to clear expiry).
- `DELETE /admin/gateway-keys/:id` revokes the key by deleting its row.
- `POST /admin/gateway-keys/bulk-delete` with `{"ids":[1,2]}` revokes up to
  100 keys in one request (used by the admin UI's bulk revoke control).
- `POST /admin/gateway-keys/:id/rotate` replaces the hash and returns a new
  plaintext `key` once; the old key stops working immediately on purged isolates.

Keys are generated server-side with a CSPRNG (`ar-` + 32 random bytes base64url).
D1 stores only the SHA-256 hex hash and an 8-character display prefix, never the
plaintext. Labels use the provider-key identifier rules and there is a 100-key
cap. The plaintext is shown only in the create/rotate response and can never be
retrieved again; copy it immediately. Existing gateways must apply migration
`0002` before using these routes.

Incoming gateway credentials are checked against configured env bindings first
(constant-time), then against D1 by key hash. A D1 key must be enabled, unexpired,
and linked to an enabled config policy. Lookups are cached in isolate memory for
45 seconds (invalid/unknown hashes for a short negative TTL) so warm requests do
not query D1 and no per-request writes occur. Admin PATCH/DELETE/rotate purge the
cache immediately on the serving isolate; other isolates keep a cached decision
until the 45-second TTL expires, so revocation is bounded by that TTL rather
than instantaneous globally. D1 failures return a generic `503`; missing, invalid,
disabled, expired, and revoked credentials all return the same `401`. The
`GATEWAY_KEY` env binding is optional: if set it still works as a bootstrap or
fallback, and if unset D1 keys alone are enough.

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

### Encrypted provider keys

Set the optional Worker secret `ENCRYPTION_KEY` before adding keys through the
admin API. Its value must be standard base64 for **32 cryptographically random
bytes** (for example, generate it with `openssl rand -base64 32` and supply it
through interactive `npx wrangler secret put ENCRYPTION_KEY`). Keep a protected
backup outside this repository. Existing binding-only configurations do not
require this secret.

- `POST /admin/providers/:id/keys` with `{"label":"primary","value":"PROVIDER_KEY"}`
  adds an enabled key; the response contains only `label` and `masked`
  (`********` followed by the last four characters).
- `GET /admin/providers/:id/keys` lists stored-key metadata and legacy bindings;
  `GET /admin/providers/:id/keys/:label` returns metadata, never a stored value.
- `PATCH /admin/providers/:id/keys/:label` with `{"enabled":false}` or
  `{"enabled":true}` disables/enables a key.
- `DELETE /admin/providers/:id/keys/:label` removes it. Duplicate labels return
  `409`; rotate provider credentials by adding a new label, testing it, and
  deleting the old label. Legacy `{ "id", "secret" }` binding CRUD remains
  supported on these routes.

Labels use the existing identifier rules (1–128 ASCII letters/digits/`_.-`).
Values must be 5–4096 non-whitespace printable ASCII characters, suitable for
an upstream authorization header. The existing 32-key/provider limit applies.
OAuth/Antigravity credentials continue to use Worker secret bindings.

AES-256-GCM runs in WebCrypto with a fresh random 96-bit nonce and a 128-bit
authentication tag per key; provider ID and label are authenticated additional
data. D1 stores ciphertext and metadata in the `provider_keys` table (see
`migrations/0001_provider_keys.sql`), separate from the non-secret `config` in KV.
Config/export/import contain neither ciphertext nor plaintext; import does not
overwrite the encrypted key store. Config backups alone cannot restore provider
credentials. Keep original provider credentials in a protected secret manager.
Deleting/recreating a provider with the same ID reuses its separately stored
keys; delete those keys first when retiring a provider.

Enabled encrypted keys take priority as a pool, using the existing round-robin
and cooldown logic. When none are enabled, resolution falls back to configured
legacy bindings. A stored label shadows the same legacy ID even while disabled;
delete it to restore that binding. Encryption/decryption or D1 failures return
a generic error rather than silently switching credentials. Isolate memory
caches decrypted keys **and missing/disabled entries for 45 seconds**. Warm
requests do not query D1; cache refresh performs reads/decryption, never writes.
Admin create/update/delete purges this isolate's cache immediately. Other
isolates keep their cached copy until the TTL expires, so revocation is not
instantaneous across isolates; use provider-side revocation when immediate
invalidation is required. Serialize admin writes to the same provider.

**Migrating existing KV ciphertext to D1:** apply the D1 migration first, then
run the one-time copy (it leaves `provider-keys:*` KV entries intact as a
rollback copy and prints only provider/label counts):

```sh
npx wrangler d1 migrations apply DB --remote
npm run migrate:keys
```

After verifying `/admin/providers/:id/keys` and a provider test, delete the old
`provider-keys:*` KV entries manually. The migration script never logs values,
ciphertext, or nonces.

**Rotating `ENCRYPTION_KEY`:** there is one encryption key, no automatic rewrap
or old-key fallback. Do not replace it while old ciphertext is still in use:
old entries become undecryptable (and cached plaintext may work temporarily).
For a controlled rotation, retain all original provider values securely, prepare
working legacy bindings or a maintenance window, delete encrypted entries while
the old key is active, and wait for cache expiry. Set a new random
`ENCRYPTION_KEY`, then POST each original value again and test each provider.
Allow for propagation before removing temporary bindings or the old-key backup.
If originals are unavailable, reissue credentials at the provider first. Losing
the encryption key makes ciphertext unrecoverable; compromising it together
with D1 access exposes all stored values. Plaintext exists in isolate memory
and is sent only to the configured upstream; use trusted provider URLs and keep
`ADMIN_KEY`, D1 access, and Worker deployment access restricted.

## Admin UI

`GET /admin/ui` serves one static HTML page (a Rust `include_str!` constant, inline
vanilla JS, no framework, no build step, no third-party asset) for adding,
listing, enabling/disabling, and deleting provider keys, fetching provider model
catalogs, enabling/disabling individual models, and for creating,
listing, toggling, bulk-revoking, and revoking admin-managed gateway client keys.
Gateway key creation uses a policy dropdown loaded from config, an optional expiry
field, and a one-time reveal box with a Copy button; the reveal lives only in page
memory/DOM, is never written to storage or the URL, and is cleared on
navigation, reload, Lock, or a new create. It has no other features: no usage
dashboard, no billing.

**Auth model.** The page is public and contains no secrets, so it loads without a
credential. The operator types `ADMIN_KEY` into a password field; the value lives
only in page memory (never in a URL, cookie, storage, log, or page text), is sent as
`Authorization: Bearer …` on each request, and is cleared from the input and from
memory after submit and on Lock. Because it is memory-only, reloading the page asks
for the key again. Every call still goes through the normal admin path, so the
separate admin rate limits cover this page: successful admin requests use
`admin:all` (600/minute per isolate), while failed admin authentication uses
`admin:auth-failed` (60/minute per isolate). A wrong or missing key returns `401`
without disclosing anything. The list
is loaded once on connect and on an explicit Refresh click; there is no polling.
Keys are masked server-side (`********` plus the last four characters), so the page
never receives or shows a full value, including right after adding one.

**Serving and headers.** The route is answered from a compile-time constant before
the `/admin/` auth branch, so serving it performs no D1 or KV operation; the runtime
test runs it in an instance with neither binding. It also skips the CORS wrapper, so
its cache headers survive unchanged:

| Header | Value |
| --- | --- |
| `Content-Type` | `text/html; charset=utf-8` |
| `Content-Security-Policy` | `default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'` |
| `X-Frame-Options` | `DENY` |
| `X-Content-Type-Options` | `nosniff` |
| `Referrer-Policy` | `no-referrer` |
| `Cache-Control` | `public, max-age=3600` |

The page references no external URL at all, builds DOM with `textContent` instead of
`innerHTML`, and every non-GET method on the path returns `405`. Bulk import takes
one `provider:label:key` per line, posts them one at a time from the browser, and
reports per-line results without echoing keys; the textarea is cleared once
submitted. `script-src`/`style-src` still allow inline code because the page is one
self-contained file; tighten them to a nonce or a same-origin script if you add one.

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
exposure; **production Free-plan CPU compliance has not been measured** (see
Profiling below).

### Profiling scenarios (native, not Workers CPU)

Ignored Rust tests measure the two known hot paths; run them with:

```sh
cargo test --release --lib profiling_ -- --ignored --nocapture
```

Measured locally with `rustc 1.99.0` on an Intel Core i5-12400F (native
x86_64 `--release`, indicative only — not WASM/workerd CPU time):

| Scenario | Workload | Result |
| --- | --- | --- |
| Translate Messages → Chat → Responses | ~250 KiB body, 200 iterations | 118–177 ms total (≈0.6–0.9 ms/iteration) |
| Translate Completions → Chat → Messages | ~250 KiB body, 200 iterations | 117–137 ms total (≈0.6–0.7 ms/iteration) |
| Aggregate Chat → Responses stream | 1024 deltas × 512 B (512 KiB retained), 1 request | 302 ms before fix → 14.5 ms after |

The aggregation fix replaces a per-delta `format!("{old}{s}")` copy of the
accumulated text (quadratic in retained bytes) with an in-place `push_str`,
and applies the same append-only change to streamed tool-call arguments in
Responses output. Translation near the 256 KiB limit is dominated by ordinary
clone-plus-serialize work; no quadratic path was found there. These native
numbers **do not establish Free-plan compliance**: workerd CPU accounting and
WASM speed differ, and even after the fix a worst-case aggregation request
(512 KiB over 1024 deltas) costs ~14.5 ms natively before network, KV, and
upstream parsing in the real pipeline. Real-workload profiling on deployed
Workers is still required before claiming the 10 ms Free budget.

```sh
cargo fmt --check
cargo test
cargo check --target wasm32-unknown-unknown
worker-build --release
npm run test:runtime
npm run deploy -- --dry-run
```

The workerd suite loads compiled WASM with KV, D1, and a mock upstream. It checks auth,
CORS, the public `/admin/ui` page and its headers, native fields, HTTP/SSE fallback,
translation, legacy completions,
embeddings/images pass-through and gating, combo round-robin, dedicated
xingchi/jarvis/agentrouter/freepi adapters, malformed upstream handling,
admin mutations, large bodies, rate/body limiters on the new routes, and
heartbeat behavior. It requires no live secrets.

## Compatibility scope

This is a backend port of the core gateway flow, not full feature parity with the
TypeScript reference at `7ae81451ccf7a4c4f33e692a4b854c551540b607`.
There is no usage or billing dashboard (the only UI is the static provider/gateway
key page at `/admin/ui`), no D1 usage/billing ledger (D1 stores only encrypted
provider keys and gateway key hashes), MCP, proxy transport, or
weighted/fastest/cheapest routing (combo strategies are `ordered` and
`round_robin` only). Embeddings and images are `openai_compat` pass-through
only, with no translation or streaming. The dedicated `xingchi`, `jarvis`,
`agentrouter`, and `freepi` adapters cover their session headers, forced
streaming, and endpoint recovery in memory only (no persistent endpoint
preference, no FreePi ad/cost flow). Cross-protocol translation supports common
text, images, reasoning, and function tools; provider-specific fields are preserved
only on matching native paths. Stateful Responses input requires
`openai_responses`; translation rejects `previous_response_id`.

Live provider credentials, OAuth accounts, deployed KV consistency, client
disconnect behavior, and production CPU/memory limits require deployment testing.

References: [Workers limits](https://developers.cloudflare.com/workers/platform/limits/),
[KV limits](https://developers.cloudflare.com/kv/platform/limits/),
[D1 limits](https://developers.cloudflare.com/d1/platform/limits/),
[Worker secrets](https://developers.cloudflare.com/workers/configuration/secrets/).
