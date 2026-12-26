# Draft plan (input to the grilling session)

Name: **debil** (repo name; no branding of others). Rust + GPUI 0.3 + gpui-component 1.1. Linux first; keep macOS/Windows compiling by not using platform APIs.

Goal: a native agent command center that runs many coding agents side by side.

1. Crates: `debil-core` (no UI: event model, providers, store, git, permissions) and `debil` (GPUI app).
2. Providers behind one `Provider` interface emitting one normalized event stream:
   - **OpenAI-compatible HTTP** ("openapi like apis" read as OpenAI-like APIs): chat completions streaming with our own agent loop and tools (read, write, edit, list, grep, bash). Any base URL + key env var.
   - **Claude**: Claude Agent SDK protocol, i.e. `claude` CLI with stream-json both ways and control requests for permissions. No Node dependency.
   - **Codex**: `codex app-server` JSON-RPC over stdio (what the Codex SDK drives).
   - **ACP**: any agent in a registry.json, using the official Rust crate or a hand-written client.
3. UI: Agent | Editor switch, sidebar with spaces, Board (Running / Blocked / Ready) and List, search and filters, session view (markdown transcript, thoughts, tool cards, approvals, queued messages, plan), changes panel with diffs, quick review, terminal panel, light editor, settings, command palette, themes.
4. Modes: Code, Ask, Plan, Bypass mapped to each provider. Smart left out.
5. Worktree chosen at session start.
6. Persistence: local files under XDG data dir.
7. Out of scope, filed as issues: cloud VMs, handoff, in-app browser, Tab completion, Fusion, LSP, integrations, computer use, plugins.
8. Tests: unit tests with fake provider processes and a mock HTTP server; live tests against real claude and codex; screenshots of the running app under a virtual display.
