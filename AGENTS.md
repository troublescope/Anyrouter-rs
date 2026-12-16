# Anyrouter Rust gateway

Use `.opencode/skills/rust-skills/SKILL.md` for Rust changes. Read the relevant
rule files beside it before editing. This gateway runs on single-threaded
Workers WASM: use workers-rs futures and timers rather than introducing Tokio,
and keep `RefCell` borrows out of `.await` points.

Verification:
- `cargo fmt --check`
- `cargo test`
- `cargo check --target wasm32-unknown-unknown`
- `worker-build --release`, then `npm run test:runtime` for HTTP/stream changes.

Preserve native request fields, bounded memory, and fallback only before output.
Never put API keys or OAuth credentials into configuration or logs; config stores
Worker secret binding names.
