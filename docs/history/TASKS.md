# Tasks

Parts of the original that are missing here, in the order they are worked on. S, M and L are sizes. A task is done when it
was seen working in the real window; tests alone are not enough.

| # | Task | Size | State |
|---|---|---|---|
| 1 | Wayland: windows, menus, clipboard, scaling, notifications, keyring | S | done |
| 2 | Accept or reject one part of a change, not only a whole file | M | done |
| 3 | Browser as a tool for Claude, Codex and ACP agents | M | done; ACP in tests only |
| 4 | Browser console for people and agents, requests of the page | S | done |
| 5 | Choose fonts; `Ctrl+Shift+L` copies a link to the session | S | done |
| 6 | Several folders in one session | M | done; Codex without a real model |
| 7 | Pictures in Files and in answers | S | done |
| 8 | Mention an MCP server with `@`; questions from MCP servers; OAuth sign-in | M | done |
| 9 | Pull request of a session: state, checks, comments to the agent | M | done; GitHub, tried with a stand-in for `gh`; see 22 |
| 10 | Arena: one task, several agents, keep one result | M | done |
| 11 | Sandbox for the commands of the API agent | M | done; Linux only |
| 12 | Tab suggests edits away from the cursor | M | done; with a scripted model |
| 13 | [Remote servers over ssh](../REMOTE.md), first version | L | done; a container and a stand-in, no far server |
| 14 | Language servers in the editor: errors, completions, go to definition, uses, rename, format, quick fixes | L | done; tried with Python, TypeScript 7 and Rust, here and in the container |
| 15 | Mermaid diagrams and PDF files | M | done |
| 16 | Dev containers, on top of 13 | M | done; the program `devcontainer` has to be installed |
| 17 | Computer use | L | done; [Linux](../issues/computer-use.md), with a scripted model |
| 18 | Voice input | M | done; Whisper on this computer, tried in English and Russian with a virtual microphone |
| 19 | Ready libraries instead of own protocol code | M | done; see below |
| 20 | [Second plan](PLAN-2.md): prices of models, a limit for the cost | S | done |
| 21 | Staging of files, parts and lines | M | done |
| 22 | GitLab, Gitea and Forgejo; reviews of pull requests | L | done; Gitea and Forgejo live, GitLab against a stand-in |
| 23 | Subagents in the background, at the same time, nested, resumed | L | done; with scripted models |
| 24 | Editor: downloads of language servers, debugger, accept and reject, buttons above functions | L | done |
| 25 | Browser: Design Mode, developer tools, tab in the editor, `localhost` of a server | L | done |
| 26 | Computer use: accessibility tree, one program, GNOME | L | done on GNOME 48; KDE not tried |

**Libraries (19).** MCP and its OAuth sign-in use `rmcp`, ACP uses `agent-client-protocol`, times of automations `chrono`, mouse and screen
`enigo` and `xcap`, speech `whisper-rs` and the speech parts of gpui-component. The client for language servers stays our own, on
top of `lsp-types`: there is no official one for Rust, and `async-lsp` would replace about 60 lines and bring a second, older `lsp-types`.

Not possible without a service of our own: cloud agents and handoff to them, sharing by link, team administration.
Not possible to test here: WSL, macOS, Windows.
