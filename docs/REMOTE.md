# Remote servers

The window is on the laptop. The project, the agents, git and the terminal are on a server that `ssh` can reach.
Choose it on the home page: the folder button, then "Folder on a server…". Or start `debil me@server:/home/me/app`.

A running Docker container works the same way ("Folder in a container…", `debil docker:NAME:/work/app`). A project with a
`devcontainer.json` can be opened in its dev container; this needs the program `devcontainer` and Docker. The home page offers it
once per project. The palette (Ctrl+Shift+P) can open it, build it again, build it without the cache, and go back to the folder here.
A container that is built again keeps its name, so its sessions go on.

## Scope

ssh came first. Since then the server keeps running, and the sessions live there. [PLAN-3.md](PLAN-3.md) says how and what is next.

| | Built | Later |
|---|---|---|
| Connection | the system `ssh`; the app asks for passwords, passphrases and unknown host keys | |
| Server | Linux, x86_64. arm64 is prepared but was never built | macOS |
| Files, search, editor, git, changes, worktrees, pull requests | on the server | |
| Agents: Claude, Codex, ACP, API | run on the server, with the login that is there | |
| Tests, terminal apps, debugger with its breakpoints | run on the server, for you and for the agent, and go on while the laptop is away | in containers |
| Terminal | belongs to the server: it comes back with the connection, also after the app was closed, and ends with its tab | in containers |
| Skills, rules, MCP servers, hooks | those of the server | a button to copy yours |
| List of sessions and transcripts | on the server, the laptop keeps the last known list; those of a container on the laptop | older sessions, which are still on the laptop, move there |
| Laptop goes offline | the agent keeps working, also through the queue; a question waits for you; the app connects again by itself | |
| Browser, Android emulator, computer use | on the laptop, for you and for agents on the server; the laptop asks you before it does what they want | in containers |
| Notifications | on the laptop | |
| Ports of the server | `LocalForward` in the ssh settings | opened when needed |

## What others do

| | The original | Zed | Claude Code desktop | Codex app |
|---|---|---|---|---|
| Transport | ssh with an extension of its own; also WSL, dev containers, and agent hosts since September 2026 | the system `ssh`, one shared connection | the system `ssh` | ssh, starts `codex app-server` there |
| Installed on the server | its own server | own server in `~/.zed_server`, same version as the app | Claude Code and a helper in `~/.claude/remote/` | nothing, `codex` must be there already |
| Stays on the laptop | UI | UI, model calls, unsaved text | UI | UI |
| Laptop goes offline | not looked up | the server keeps running, the app attaches again | the task keeps running | not documented |

The original is a client with a server too, and its agents can run on another machine.
Sources: [Zed docs](https://zed.dev/docs/remote-development), [Zed on its design](https://zed.dev/blog/remote-development),
[Claude Code](https://code.claude.com/docs/en/desktop-ssh.md), [Codex](https://learn.chatgpt.com/codex/remote-connections).

## How it works

```
laptop                                   server
debil (GPUI)
  core::host ── ssh ── stdin/stdout ──── debil-server ── socket ── debil-server daemon
     calls: files, git, search, pull        only carries lines        core::serve runs the same functions of debil-core
     sessions: requests ->                                            core::server, the same one that is inside the app
               <- what has changed
               <- what terminals write                                 login shells, terminal apps, tests, debugger
```

- **A path tells its computer.** `/ssh:me@server/home/me/app` is an ordinary path to everything that only keeps it: sessions,
  workspaces, rules, trust. `core::calls` looks at the start and asks the server, or calls the function here. Nothing else has to know.
- **`debil-server`** is a program without a window, built from `debil-core`. The app copies it to `~/.cache/debil/server-<hash>`
  the first time, over the same connection (`docker exec` for a container). The hash is that of the file, so app and server always fit together. It needs
  no port, no root and no internet.
- **The daemon** is started by the first connection and stays when that ends. There is one for each person. Its data is in `~/.local/share/debil/server`,
  which only its user can open: sessions, pictures, a log and the socket. It ends after half an hour without a window, work, queued messages, automations,
  tests, terminal apps and programs in the debugger. An open terminal alone keeps it for a day.
- **Sessions in a container** are not kept by its daemon but by the app, since a container that is built again starts empty.
- **After an update of the app** an idle daemon is replaced by the new one. One that is at work goes on if both speak the same protocol.
- **Lines of JSON** go over stdin, stdout and the socket. A call has an id and gets one answer. Requests about sessions have numbers, so that
  nothing is done twice after a lost connection.
- **Permission rules stay on the laptop** and are sent with each connection and when they change. The server decides with them, since it knows
  where links lead. While nobody is connected, it uses the last ones.
- **An API key** is sent when you tell a session of that agent to work there, and only held in memory. The app remembers which agents you used on which
  server. If a session there names another one, as one made from elsewhere does, it asks before it sends that key. After a restart of the server such a session waits
  for the app. Agents such as Claude and Codex use the login they have on the server.
- **What agents do on the laptop** (browser, emulator, computer use) is asked for by the server and decided by the app, with its own rules and questions. Nothing that the
  server says makes it less strict: "Bypass" counts only for sessions where you chose it in this app. Of several windows the one you wrote from last is
  asked. With none the agent is told so and goes on. `localhost` in such a page is the server.
- **The window never waits long.** Its own thread gives up after 0.4 seconds and never connects. Everything else runs in the background.
- **ssh asks through the app.** The app starts itself as `SSH_ASKPASS`, and what is typed goes over a local socket to ssh. It is not kept.
- **A dev container gets what its settings say:** the user, `remoteEnv`, and the start commands again after it was stopped. Only
  `initializeCommand`, which runs on the laptop, waits for the dialog in which you agree to it.
- **What ssh and a build said** is in `connections.log` beside the sessions. The palette opens it.
- **ssh notices a dead connection** after about 45 seconds. The session says so, and the app tries again after 3 seconds, then less and less often, up
  to every 5 minutes. "Connect" beside the message box tries at once. A message that cannot be sent comes back to the message box.

## Building the server

The app looks for `debil-server-x86_64` and `debil-server-aarch64` next to itself, in `DEBIL_SERVER_DIR`, and where cargo leaves them:

```sh
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl -p debil-core --bin debil-server
```

## Limits

- A password is asked again for every new connection. If the host key of a known server has changed, the app refuses and says how to forget the old one.
- Programs on a server cannot use the ssh keys of the laptop unless you allow it in the settings, since whoever controls the server could use them too.
- A model at `localhost` means the server's own. `RemoteForward 11434 127.0.0.1:11434` in the ssh settings brings the one of the laptop there.
- All folders of a session are on one computer.
- Pictures in the answers of agents on a server are not shown.
- In "Smart" mode the app asks you about each new page and program, since it does not leave that to the model on the server.
- Plugins are installed on the laptop only.
- A computer without certificates of its own gets Mozilla's list beside the server, in `certificates.pem`. It is as old as the app.
- systemd may end the daemon when you log out. `loginctl enable-linger` on the server prevents that. Otherwise the next connection starts it
  again, and an interrupted turn says so.
- A server that is taken over can use the agent logins and keys that are there. It can also answer calls with anything, and ask for your browser, an emulator or, if you
  switched that on, your screen. The app asks you first, as it does for any agent. Pages at `localhost`, which come from that server, need no question.

## Tested

With a container that runs `sshd`: first copy, session, approval, sandbox, editing a file, changes, terminal, killed server during a turn, next message after that.
With a stand-in for `ssh` that runs the server on this machine: Claude with a real model in a new worktree.
With `sshd` in a container again, for the server that keeps running: see [LIVE-TEST.md](LIVE-TEST.md).
With Docker: a running container, and a dev container that was built from its `devcontainer.json`, with a session, editing, changes and the terminal in it.
A stopped one starts again, and a failed build says why.
`crates/core/tests/host.rs` covers calls, a session, passwords and a repaired copy without a window, with a stand-in for `ssh`. Not tried: a server far away, a laptop that sleeps, arm64.
