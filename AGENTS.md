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

## Instabox workflow

- Never run `cargo`, `trunk`, `wrangler`, `npm`, `worker-build`, or `rustup` in the local shell. Run them in `anyrouter-dev` with `mcp_instabox_exec`, using `cd /data/home/Anyrouter-rs && <cmd>`.
- Use MCP file tools for files in the box, not `cat` through exec for large or binary files.
- Before each task, check machine state, resume it if paused, then run a trivial command. If it is stopped, or MCP is unavailable, report the exact error and stop. Do not use local commands as a fallback.
- Git is the source of truth: commit and push locally, then `git pull` in the box. Edits made in the box are committed and pushed from the box.
- Run long jobs in the background with output redirected to a log (`nohup ... >log 2>&1 &`), then poll the log.
- Save a snapshot before risky refactors, named `pre-<batch>`.
- Never put secrets in files or commits. Pass them as environment variables in the exec call or use instabox Secrets.
- Never claim a build or test passed unless it ran through MCP exec. Report the exact command and a result summary.
- Commit small batches, one per commit, after checks pass.
- Check `mcp_instabox_get_usage` before heavy work because plan limits apply.
- Never call `mcp_instabox_delete_machine` unless the user explicitly asks.
- There is no start, stop, background-job, or restore MCP tool. Use `nohup ... >log 2>&1 &` for long jobs and poll the log. If a machine start or restore is needed, tell the user instead of improvising.

### Tools

- Run commands: `mcp_instabox_exec`
- Files in the box: `mcp_instabox_read_file` / `mcp_instabox_write_file`
- Machine state: `mcp_instabox_get_machine` / `mcp_instabox_list_machines` / `mcp_instabox_resume_machine` / `mcp_instabox_suspend_machine`
- Snapshots: `mcp_instabox_save_snapshot` / `mcp_instabox_list_snapshots`
- Usage/quota: `mcp_instabox_get_usage`
