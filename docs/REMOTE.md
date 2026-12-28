# Remote servers

The window is on the laptop. The project, the agents, git and the terminal are on a server that `ssh` can reach.
Choose it on the home page: the folder button, then "Folder on a server…". Or start `debil me@server:/home/me/app`.

A running Docker container works the same way ("Folder in a container…", `debil docker:NAME:/work/app`). A project with a
`devcontainer.json` can be opened in its dev container; this needs the program `devcontainer` and Docker. The home page offers it
once per project. The palette (Ctrl+Shift+P) can open it, build it again, build it without the cache, and go back to the folder here.
A container that is built again keeps its name, so its sessions go on.

## Scope

ssh is enough for a first version, so that is what was built. The larger plan, with a server that keeps running, is under "Later".

| | First version, built | Later |
|---|---|---|
| Connection | the system `ssh`; the app asks for passwords, passphrases and unknown host keys | |
| Server | Linux, x86_64. arm64 is prepared but was never built | macOS |
| Files, search, editor, git, changes, worktrees, pull requests, terminal | on the server | |
| Agents: Claude, Codex, ACP, API | run on the server, with the login that is there | |
| Skills, rules, MCP servers, hooks | those of the server | a button to copy yours |
| List of sessions and transcripts | on the laptop | also on the server |
| Laptop goes offline | the turn ends; the next message connects again and goes on with the same conversation | the agent keeps working |
| Browser, notifications | on the laptop, for people | agents on the server use it too |
| Ports of the server | `LocalForward` in the ssh settings | opened when needed |

## What others do

| | Devin Desktop | Zed | Claude Code desktop | Codex app |
|---|---|---|---|---|
| Transport | ssh with an extension of its own; also WSL, dev containers, and agent hosts since September 2026 | the system `ssh`, one shared connection | the system `ssh` | ssh, starts `codex app-server` there |
| Installed on the server | its own server | own server in `~/.zed_server`, same version as the app | Claude Code and a helper in `~/.claude/remote/` | nothing, `codex` must be there already |
| Stays on the laptop | UI | UI, model calls, unsaved text | UI | UI |
| Laptop goes offline | not looked up | the server keeps running, the app attaches again | the task keeps running | not documented |

Devin Desktop is a client with a server too, and its agents can run on another machine.
Sources: [Zed docs](https://zed.dev/docs/remote-development), [Zed on its design](https://zed.dev/blog/remote-development),
[Claude Code](https://code.claude.com/docs/en/desktop-ssh.md), [Codex](https://learn.chatgpt.com/codex/remote-connections).

## How it works

```
laptop                                   server
debil (GPUI)
  core::host ── ssh ── stdin/stdout ──── debil-server
     calls: files, git, search, pull        core::serve runs the same functions of debil-core
     sessions: commands ->                  Runtime, the same one that runs local sessions
               <- events
  terminal ──── ssh -tt, same connection ─ login shell in the folder
```

- **A path tells its computer.** `/ssh:me@server/home/me/app` is an ordinary path to everything that only keeps it: sessions,
  workspaces, rules, trust. `core::calls` looks at the start and asks the server, or calls the function here. Nothing else has to know.
- **`debil-server`** is a program without a window, built from `debil-core`. The app copies it to `~/.cache/debil/server-<hash>`
  the first time, over the same connection (`docker exec` for a container). The hash is that of the file, so app and server always fit together. It needs
  no port, no root and no internet.
- **Lines of JSON** over stdin and stdout. A call has an id and gets one answer. A session is started once and then gets
  commands and sends events, the same ones as inside the app.
- **Permission rules stay on the laptop** and are sent when a session starts and when they change. The server decides with them, since it knows where links lead.
- **An API key** is sent for the session and only held in memory. Agents such as Claude and Codex use the login they have on the server.
- **The window never waits long.** Its own thread gives up after 0.4 seconds and never connects. Everything else runs in the background.
- **ssh asks through the app.** The app starts itself as `SSH_ASKPASS`, and what is typed goes over a local socket to ssh. It is not kept.
- **A dev container gets what its settings say:** the user, `remoteEnv`, and the start commands again after it was stopped. Only
  `initializeCommand`, which runs on the laptop, waits for the dialog in which you agree to it.
- **What ssh and a build said** is in `connections.log` beside the sessions. The palette opens it.
- **ssh notices a dead connection** after about 45 seconds. The session says so, and the next message connects again.

## Building the server

The app looks for `debil-server-x86_64` and `debil-server-aarch64` next to itself, in `DEBIL_SERVER_DIR`, and where cargo leaves them:

```sh
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=gcc cargo build --release --target x86_64-unknown-linux-musl -p debil-core --bin debil-server
```

## Limits

- A password is asked again for every new connection. If the host key of a known server has changed, the app refuses and says how to forget the old one.
- Programs on a server cannot use the ssh keys of the laptop unless you allow it in the settings, since whoever controls the server could use them too.
- A model at `localhost` means the server's own. `RemoteForward 11434 127.0.0.1:11434` in the ssh settings brings the one of the laptop there.
- All folders of a session are on one computer.
- Agents on a server have no browser tool. Pictures in their answers are not shown.
- Plugins are installed on the laptop only.
- A computer without certificates of its own gets Mozilla's list beside the server, in `certificates.pem`. It is as old as the app.
- A server that is taken over can use the agent logins and keys that are there. It can also answer calls with anything, but it cannot ask the laptop to do something.

## Tested

With a container that runs `sshd`: first copy, session, approval, sandbox, editing a file, changes, terminal, killed server during a turn, next message after that.
With a stand-in for `ssh` that runs the server on this machine: Claude with a real model in a new worktree.
With Docker: a running container, and a dev container that was built from its `devcontainer.json`, with a session, editing, changes and the terminal in it.
A stopped one starts again, and a failed build says why.
`crates/core/tests/host.rs` covers calls, a session, passwords and a repaired copy without a window, with a stand-in for `ssh`. Not tried: a server far away, a laptop that sleeps, arm64.

## Later: a server that keeps running

A daemon on the server would own the sessions, so that they go on without the laptop. The proxy that ssh starts only connects to it. This needs:
transcripts and the queue on the server, a number on every event so the app can catch up, an id on every command so that nothing is done twice,
and a way to deal with systemd ending the daemon at logout. Approvals would wait, never be given because nobody answered.
