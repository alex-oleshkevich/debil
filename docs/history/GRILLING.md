# Design grilling record (2026-12-24)

Three rounds between two agents: an interviewer and the plan owner. The human asked for this to run without
them, so **no answer here is the human's own**. Anything below can be overruled by them.

Request: clone an agent desktop and related features in Rust and GPUI, with "openapi like apis", Codex and
Claude SDKs and ACP providers; study the product first; three rounds, then code and live test; do not block,
file an issue and move on.

## Verified facts

"Capture" means the plan owner's earlier real run. "Probe" means the interviewer's handshake, with no model call.

### Round 1
| # | Fact | Evidence |
|---|---|---|
| F1 | Codex account is out of quota until Dec 27, 07:39, so no live Codex turn is possible | capture: `usageLimitExceeded` |
| F2 | Codex `approvalsReviewer` resolves to `auto_review` even with `approvalPolicy: untrusted`; approvals may never reach the UI | capture, `config/read`, schema |
| F3 | Claude refuses a live switch to bypass unless launched for it (`bypass_not_launched`); `plan` switches live | probe, CLI 2.1.358 |
| F4 | Claude approvals arrive as `can_use_tool` with `--permission-prompt-tool=stdio` | capture: Write and Bash |
| F5 | Sessions inherit user config: Claude 27 MCP servers, Codex 4 hook runs | captures |
| F6 | `omp`, `muse`, `agy` answer ACP v1 with `loadSession: true`; `maki` has no provider and exits | probes |
| F7 | On stdin close `claude`, `codex`, `omp`, `agy` exit; `muse` was still alive after 5 s | probes |
| F8 | No `OPENAI_API_KEY`, nothing on Ollama's default port, no `bwrap` on PATH | shell |
| F9 | The container has no display or GPU; Xvfb and lavapipe exist only in a scratch sysroot | filesystem |
| F10 | Its Code mode auto-approves workspace edits; shell, web and MCP calls prompt | its modes page |

### Round 2
| # | Fact | Evidence |
|---|---|---|
| G1 | `PR_SET_PDEATHSIG` fires when the spawning thread exits, not the process | experiment: child got -9 while the parent lived |
| G2 | Codex `-c mcp_servers={}` does not clear servers; `--disable hooks/plugins/apps` and `mcp_servers.<name>.enabled=false` work | probe |
| G3 | Claude `--setting-sources= --strict-mcp-config`: MCP 27 to 0, startup context 27.3k to 20.0k tokens | probe |
| G4 | With `--allow-dangerously-skip-permissions` at launch, Claude switches to bypass and back live | probe |
| G5 | Claude `acceptEdits` also approves `mkdir touch rm rmdir mv cp sed` inside the workspace | Claude docs |
| G6 | Claude Plan mode can run shell commands that change files | Claude docs |
| G7 | Codex `collaborationMode` is not a `turn/start` parameter in the stable schema | generated schema |
| G8 | `muse` defaults to `allowAll` and offers prompting modes; `omp` has only `default` and `plan`; `agy` needs sign-in | probe: `session/new` |
| G9 | Claude `total_cost_usd` is an estimate and a running total including resumed spend; Codex gives tokens only | docs, schema |
| G10 | The official ACP crate blocks its message loop while a request handler runs | crate 5.7.0 `concepts/ordering` |

### Round 3
| # | Fact | Evidence |
|---|---|---|
| H1 | Calls approved by mode or allow rule never reach Claude's `canUseTool` | Claude SDK docs |
| H2 | `PreToolUse` hooks run for those calls too; a hook deny holds even in bypass | Claude SDK docs |
| H3 | In Claude Plan mode edits do reach our callback; `useAutoModeDuringPlan: false` sends non-read-only commands there too | Claude SDK docs |
| H4 | After `session/cancel` an ACP client must answer pending permissions with `cancelled` and should accept late updates | schema crate 1.23.1 |
| H5 | Claude `auto` was accepted here for the default model and Haiku; an unsupported model drops the session to `default` | probe, docs |
| H6 | Ollama's OpenAI-compatible API cannot set context size; a Modelfile can | Ollama docs |
| H7 | gpui-kit markdown opens links by default and has a remote image path | gpui-kit source |
| H8 | Anthropic: no claude.ai login offered by third-party products without approval; "Claude Code" not allowed as a product label | Agent SDK overview |
| H9 | The repo has no git remote | `git remote -v` |

Reported by the plan owner, not checked by the interviewer: GPUI painted black under old lavapipe because of a
32-bit visual, and renders and accepts clicks under Xvfb without Composite; Codex asks for MCP tool approval
through elicitations with no fields (the `tool_call_mcp_elicitation` feature is confirmed stable and on).

## Round 1
| Q | Question | Answer | Reason |
|---|---|---|---|
| 1 | Strict tiers, nothing later until earlier works live? | Yes; command palette and light/dark theme move to Tier 2 | avoids many shallow panels; those two are nearly free in gpui-kit |
| 2 | "openapi like" means OpenAI-compatible endpoints? | Yes; state the reading, file the alternatives | it sits in a list of model backends |
| 3 | Evidence bar per provider, gaps reported? | Yes; Codex via real binary and mock server, plus the real quota error | F1 and F8 rule out the original plan |
| 4 | Live scenarios through the real window with injected input? | Yes; gpui-kit `driver` only for screenshots and lookup | core tests can pass while the UI is broken |
| 5 | App's mode overrides CLI config? | Yes; always send it, read it back, warn on mismatch | F2 and F3 fail silently |
| 6 | Inherit user config by default? | Yes, with a "clean session" switch per agent; hidden for ACP | "my setup works here" is why people use their CLIs |
| 7 | Own loop unsandboxed, approvals as the guard? | Yes, stated in the UI, with path checks and exact rules | OS sandboxing is a separate project |
| 8 | One app-owned process per session, no daemon? | Yes; process group, `PDEATHSIG`, group kill on quit | simple ownership, no orphans |
| 9 | Our log for display, provider's for context? | Yes; JSONL events plus atomic metadata | providers cannot share one transcript format |
| 10 | "Clone" means same layout and interactions, own identity? | Yes; compare with the screens we have | clear target without copying branding |

Reference screens available: board (light and dark), session side panel in the editor, permission card, agents settings page.

## Round 2
| Q | Question | Answer | Reason |
|---|---|---|---|
| 1 | Mode table per provider? | Yes, plus Smart where the provider has its own reviewer | The original has Smart; both CLIs already implement it |
| 2 | Saved rules stay in our app? | Yes; providers only get "once" or "deny" | never edit the user's Claude or Codex config |
| 3 | `muse` is the live ACP approval test? | Yes; fall back to the crate's example agent | G8: the others cannot prove approvals |
| 4 | Messages queue by default, Stop pauses the queue? | Yes; also pauses on error and restores paused | otherwise Stop starts the next message |
| 5 | Use the official ACP crate as client? | **No.** Own line transport; schema crate as a dev-dependency for conformance tests both ways | Codex needs the same peer; ordered stream; no blocking handlers (G10); unknown variants must not fail parsing |
| 6 | One long-lived spawner thread? | Yes, running a current-thread tokio runtime that owns all agent processes and I/O | G1 |
| 7 | Show cost only where reported? | Yes; no price table | invented prices would mislead |
| 8 | Fixed Board rules, no dragging? | Yes | columns must match reality |
| 9 | Worktree from `HEAD`, warn on uncommitted files? | Yes; never auto-merge or auto-delete | no silent data loss |
| 10 | API key from env var or system keyring? | Yes; never in a plain file | launcher-started apps lack shell variables |

## Round 3
| Q | Question | Answer | Reason |
|---|---|---|---|
| 1 | Enforce Deny before the call where possible, disclose where not? | Yes; Claude via `PreToolUse` hook | H1 made Deny useless in Code, Smart and Bypass |
| 2 | Code stays default, Smart opt-in? | Yes; selector follows the mode the provider reports | H5: the mode can drop silently |
| 3 | Always answer unsupported requests? | Yes; field-less MCP elicitations become approval cards, ones with fields are declined with a notice | an unanswered request hangs the agent |
| 4 | One stop and stale-approval rule for all? | Yes | H4, and withdrawn requests exist in all three protocols |
| 5 | Duplicate copies the conversation only? | Yes; hidden for ACP | files in a shared folder cannot be forked |
| 6 | Quick review is a separate read-only session? | Yes | keeps review out of the working context |
| 7 | Treat transcript text as hostile? | Yes | agents repeat text from files and web pages |
| 8 | Minimum bar for our loop? | Yes | small models send bad tool calls and overflow context |
| 9 | Eleven-step live script, all through the window? | Yes | this is what "live test" means here |
| 10 | Finish line and handover? | Yes | prevents "done" being claimed early |

## Settled decisions

### Scope
1. Tier 1: four providers, session view, approvals, stop, queue, persistence and resume, Board, spaces.
2. Tier 2: worktrees, changes/diff, List, search and filters, settings, quick review, command palette, light/dark theme.
3. Tier 3: terminal, light editor. Unfinished items are hidden in the UI and get an issue file. No dead buttons.
4. "openapi like" = OpenAI-compatible `/chat/completions` with streaming and tool calls, any base URL, optional key, custom headers.
5. The editor is a file tree with basic editing and saving, never described as an IDE replacement.

### Modes
| Mode | Claude | Codex | Our loop |
|---|---|---|---|
| Code (default) | `acceptEdits` | `workspace-write` + `untrusted`, reviewer `user` | edits auto, bash asks |
| Smart | `auto` | `on-request` + `auto_review` | not offered |
| Ask | `default`, edit tools and Bash disallowed | `read-only` + `never`, reviewer `user` | read tools only |
| Plan | `plan`, `useAutoModeDuringPlan: false` | `read-only` + `never` + planning instructions, reviewer `user` | read tools + plan prompt |
| Bypass | `bypassPermissions` | `danger-full-access` + `never`, reviewer `user` | all auto |

6. ACP shows the agent's own modes. Allow-all defaults get a warning badge, and a prompting mode is preselected if one exists.
7. The selector shows the mode the provider reports. Tooltips state the differences. Claude Bypass restarts with `--resume` after confirmation.

### Permissions
8. One app-side rule layer per workspace: Deny > Ask > Allow; exact commands, path globs for files; once / session / always; deletable in settings.
9. Claude: Deny and Ask checked in a `PreToolUse` hook in every mode. Our loop: before every call. Codex and ACP: only when the agent asks, and settings say so.
10. Ask and Plan override saved Allow rules; edits are refused there. Deny is a guard, not a sandbox.
11. Our loop: canonical paths including symlinks, prompts outside the workspace, no prefix match on compound commands, timeouts, output caps, provider keys removed from the tool environment.
12. Approval cards show the full command, with control and bidirectional characters visible.

### Processes and protocols
13. One long-lived thread with a current-thread tokio runtime owns every agent process and its I/O.
14. Each child gets its own process group and `PDEATHSIG`, with a `getppid()` check. Stderr is drained into a capped buffer.
15. Start on first message. Quitting with running sessions asks first, then kills groups. Strip `CLAUDECODE` and `CLAUDE_CODE_*`, keep `CLAUDE_CONFIG_DIR`.
16. Shared newline JSON-RPC peer for Codex and ACP; responses and notifications stay in one ordered stream; nothing blocks on a handler.
17. Unknown notifications are logged and skipped. Unknown requests always get an error reply (`-32601`, or Claude's error `control_response`).
18. ACP v1 only, `terminal: false`, `fs` through the workspace path check.
19. Stop: protocol interrupt, 5 s, TERM, KILL. Pending cards close as "cancelled". Each request is answered exactly once. Late output joins the stopped turn.
20. Clean sessions use the flags in G2 and G3.

### Sessions and data
21. Per session: append-only JSONL plus atomic metadata. Tolerate a cut last line; lock against a second app instance.
22. Resume through the provider's own ID. If that fails, keep the transcript readable and say the context is gone.
23. Queue is app-owned, editable, one message per successful turn; paused by Stop, errors, quota and restart. "Send now" interrupts first.
24. Board: Running = active turn. Blocked = approval, question, error, sign-in, quota or interrupted, with the reason shown. Ready = finished, stopped or new. Unread is a separate dot.
25. Duplicate: Claude `--resume --fork-session`, Codex `thread/fork`, copy for our loop; warns that files are shared; disabled during a turn.
26. Worktrees: under our data directory, branch `debil/<slug>` from `HEAD`; removal only when clean, without `--force`. Changes are measured from the recorded start commit.
27. Tokens shown where reported; dollars only from Claude, marked "estimate", latest total not a sum; nothing shown when unknown.
28. Keys: env var, then system keyring, then this run only. Redacted everywhere. Warn on plain `http://` to non-local hosts.
29. Agent binaries are found through the login shell's `PATH`, with a manual override.

### Our loop, review, rendering
30. Tool-call fragments joined by index; bad JSON and unknown tools returned as tool errors, stop after 3 in a row; 50 steps per turn.
31. Context size set per endpoint; old tool output dropped first, with a notice. Retry only 429 and 5xx before output starts. Load `AGENTS.md`.
32. Quick review: separate read-only session, diff since baseline, size cap with omitted files listed, findings by file and line, "Send to session", plain-text fallback.
33. No remote images; only `http` and `https` links, on click, with the address visible; terminal escape codes stripped.

### Live script (release build, real window, injected input, one screenshot per step)
1. Claude: streamed reply, approve one command, deny another, file changed on disk.
2. Restart, reopen the session, show it remembers.
3. Stop mid-turn with a queued message; queue stays paused.
4. `muse`: approve, deny, cancel. `omp`: stream and resume.
5. Local model: full tool loop that edits a file.
6. Codex binary with mock server: command and file approval; plus the real quota error.
7. Three sessions at once across Running, Blocked, Ready.
8. Worktree session, diff view, quick review.
9. A Deny rule blocks an edit in Code mode.
10. `kill -9` the app: no direct child survives; history reloads.
11. A 5,000-item transcript scrolls and accepts typing while streaming.

A failed step is reported as failed, never dropped. Live tests use clean sessions, plus one inherited run.

### Finish line
34. `cargo test`, `clippy -D warnings` and a release build pass, and the script has run on that build.
35. README: install, system libraries, the "openapi like" reading, mode table, known gaps, what was not tested.
36. Issues are one file each in `docs/issues/`. No remote created. Work stays uncommitted, and the report says so.
37. The agent is labelled "Claude". The app offers no Claude login and uses the CLI the user signed in to. No names of others, logos or icons.
38. The final report opens with what does not work.

### Issues to file
Codex real-model rerun after Dec 27; OpenAPI specs as tools; app HTTP API; Responses API; OS sandbox for our loop;
mid-turn steering; MCP elicitations with fields; full context compaction; ACP duplicate; Claude login terms check before
public release; surviving grandchildren after `kill -9`; plus the plan's exclusions: cloud VMs, handoff, in-app browser, Tab
completion, Fusion, LSP, integrations, computer use, plugins.

## Residual risks
- **Interpretation:** "openapi like" may mean something else to the human. It is one line to correct, but real work to change.
- **Codex:** real-model behaviour and Smart mode stay unproven until quota returns.
- **Deny rules** cannot stop Codex or ACP agents from actions they do not ask about.
- **Rendering:** tested only on software-rendered X11. Wayland, real GPUs, macOS and Windows are untested.
- **Protocol drift:** the Claude control protocol and Codex app-server change between CLI versions; `codex app-server` tooling is marked experimental.
- **Own ACP transport** gives up the official crate's fixes; conformance tests cover message shapes, not agent quirks.
- **Orphans:** grandchildren can survive if the app is killed with `kill -9`.
- **Inherited config:** a user's hooks and MCP servers can slow or alter a session in ways the app does not control.
- **Expectations:** The original is a full VS Code-based IDE with cloud agents. This is a command center with a light editor.
