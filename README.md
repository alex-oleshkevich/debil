# debil

A desktop command center for coding agents, written in Rust with [GPUI](https://www.gpui.rs). It runs several
agents side by side, shows which ones wait for you, and lets you look at what they changed.

It is an independent project.
What was studied and decided is in [docs/RESEARCH.md](docs/RESEARCH.md) and [docs/history/GRILLING.md](docs/history/GRILLING.md).

![A session with the agent's changes beside it](docs/screenshots/changes.png)

## What it does

**Sessions**

- Many at once, in tabs or side by side, grouped by time, project, status or folder. Child sessions are listed below their parent.
  A page with all of them has a list, a board, and filters by status, workspace, pull request and agent.
- Each works in your folder or in a git worktree of its own, and survives a restart.
- Messages for a working agent are queued, or join the current turn. `/goal` keeps an agent going until something holds.
- A side chat asks questions without disturbing the main agent.
- `@` adds files, rules, codemaps, MCP servers, other sessions and the terminal. `/` runs skills and commands. Selected text goes into the message with Ctrl+L.
- One session can work in several folders. Arena gives one task to several agents and keeps the result you pick.
- Dictate messages. Whisper runs on this computer; its model (190 or 574 MB) is downloaded from huggingface.co after you agree.

**Control**

- Modes Code, Smart, Ask, Plan and Bypass. Approvals once, for the session or always, and a command can be changed before it runs.
- Rules per folder: `Exec(cargo test)`, `Edit(src/**)`, `Fetch(example.com)`, `Outside(git push)` for commands that leave the sandbox. Deny wins over Ask,
  and Ask over Allow.
  Worktrees follow the rules of the folder they came from.
- On Linux, commands of the built-in agent can run in a sandbox that lets them write only in the folder, and keeps them off the network
  if you want. It is off until you choose it in the settings of the agent.
- The built-in agent asks before it reads files that look like keys or passwords, and `.debilignore` keeps it out of others. A switch in its
  settings makes it ask about every file Git ignores.
- Changes with comments on lines, reject per file or per part, commit with a written message, and a quick review by another model.
- Reject and going back leave your own edits alone where they can, and can be undone. Checkpoints with names to go back to.
  Files can go back to how they were before a message.
- The pull request of a session: checks, comments and failures, sent to the agent on a click. GitHub through `gh`, GitLab, Gitea and
  Forgejo with a token. Its diff and discussions are shown here, with answers and reviews. Files, parts and lines can be staged.

**Other computers**

- Work in a folder on a server over ssh, in a running Docker container or in a dev container. The window stays here; files, agents,
  git and the terminal are there. "Folder on a server…" and "Folder in a container…" are in the File menu, in Ctrl+K and behind the folder
  button of a new session. See [docs/REMOTE.md](docs/REMOTE.md).

**Models**

- Fusion: a strong model leads and hands routine work to a cheaper one. Adaptive: a model is picked for every message.
- What an answer, a session and its subagents cost, and a limit for it. Prices come from [models.dev](https://models.dev).
- Effort and fast mode where a model has them, remembered for each model.

**Beside the session**

- Panels that you arrange as you like: drag a tab to any side, split a group with Ctrl+\, fill the window with one of them. Every open file is
  a tab of its own, so code can stand next to the conversation, the changes or another file. Terminal, tests and debugger open below the others.
  The arrangement is kept for each session.
- The column on the left lists the sessions, the files of the session in front, or what a search found in them.
- A browser where you can point at an element to talk about it. Agents can use it too: open pages, click, type, read the console.
  Design Mode changes text, colours and spacing on the page and hands the changes to an agent. The developer tools are those of Chrome.
- An Android emulator that you and the agent use together: a live screen, touches and keys, the log beside it, and a note when an app
  crashes. Agents press elements by name, type, read the log, install and start apps, after you allow it, and wait while you touch the
  screen or have taken it over. It needs the Android SDK and a virtual device; nothing of it is downloaded.
- Computer use: an agent looks at the screen and uses the mouse and keyboard, after you allow it. It reads
  buttons and fields by name where programs tell them, and can be kept to one program.
- Terminal apps (TUI) on a screen that you and the agent share: it reads the text and the colours, presses keys, clicks, waits for a text and
  changes the size. Pick a size such as 80 × 24, switch the background, compare two screens, add the screen or chosen cells to the message, or take over.
- A terminal that turns a description into a command, files with pictures, Mermaid diagrams, PDF, tables and sound, progress.
- An editor with search, inline edits (Ctrl+I) and Tab completion, also away from the cursor, which is off for files in `.gitignore`
  or `.debilignore`. Language servers add errors, completions, go to definition, rename, format and quick fixes; a missing one is
  downloaded after you agree. A debugger for Python, Rust, C, C++, Go and JavaScript, and a tab for tests with a tree, the output and "Fix".
  What an agent changed can be accepted or rejected there.
- Wiki and codemaps written from the project, automations on a schedule, plugins, skills, hooks, MCP servers and subagents in formats of
  its own and of Claude Code. Rules and skills of Cursor, Windsurf, Codex and others are read as well, and so are the MCP servers of Claude Code,
  Cursor, OpenCode and Zed and the hooks of Claude Code; `read_config_from` in `~/.config/debil/config.json` or in `.debil/config.json`
  of a project turns that off. Hooks run for API agents only, as Claude Code and Codex have their own.

More pictures: [new session](docs/screenshots/home.png), [a file and the tests](docs/screenshots/editor.png), [browser](docs/screenshots/browser.png), [panels side by side in the dark theme](docs/screenshots/dark.png).

## Agents

| Kind | How it is connected | What you need |
|---|---|---|
| Claude | The protocol of the Claude Agent SDK, spoken to the `claude` CLI | `claude`, signed in |
| Codex | The protocol of the Codex SDK, spoken to `codex app-server` | `codex`, signed in |
| ACP | Agent Client Protocol version 1 over standard input and output | Any ACP agent, from the public registry or your own list |
| OpenAI-compatible API | `/chat/completions` with streaming and tool calls, and a built-in agent loop | A base URL, a model, and a key if the server wants one |

OpenAI-compatible are OpenAI, OpenRouter, Ollama, llama.cpp, vLLM, LM Studio and many more.

The app never downloads agent programs, and signing in is left to each agent: in its own program, or for ACP on its request. Registry agents that come as npm or Python
packages are started with `npx` or `uvx`, which fetch them. API keys are read from the environment or kept in the
system keyring.

### Modes

| Mode | Claude | Codex | OpenAI-compatible API |
|---|---|---|---|
| Code | Edits freely in the folder, asks before most commands | Edits freely in the folder, asks before commands it does not trust | Edits freely in the folder, asks before every command |
| Smart | Claude's auto mode decides | A second model decides | Commands that only read run, dangerous ones ask you, a small model decides on the rest |
| Ask | Reads only | Reads only | Reads only |
| Plan | Reads, then proposes a plan | Reads, then proposes a plan | Reads, then proposes a plan |
| Bypass | Never asks | Never asks, no sandbox | Asks only to leave the sandbox |

In Code mode the API agent and Codex also ask before they edit what can start programs later: the settings of git, editors
and agents, and hooks.

ACP agents bring their own modes. Claude and the API agent check every action against your rules. Codex and ACP
agents decide for themselves when to ask, so there a rule only covers what they ask about.

An ACP agent gets the browser, terminal apps and the other tools of Debil too. Some take them only in a folder they trust, such as Muse: Debil says so
if the agent did not connect. Some ask by themselves before each call, such as Grok and Qwen Code, and Debil asks after them.

## Build

Rust 1.100 or newer. On Debian or Ubuntu:

```sh
sudo apt install build-essential cmake pkg-config clang libclang-dev libssl-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-xcb-dev libxcb1-dev libxcb-randr0-dev libxcb-res0-dev libfontconfig-dev libasound2-dev \
  libpipewire-0.3-dev libspa-0.2-dev libvulkan1 mesa-vulkan-drivers
cargo run --release -- ~/projects/some-repo
```

A Vulkan driver is needed. The software one from Mesa works, just slower. The finished program needs `libasound.so.2` and
`libpipewire-0.3.so.0` to start. Set `GGML_NATIVE=OFF` when you build for other computers: without it, speech recognition uses
everything the processor of this one can do and may crash on an older one.

Remote servers need a second program, `debil-server`. How to build it is in [docs/REMOTE.md](docs/REMOTE.md#building-the-server).

```sh
cargo test                                  # unit tests and all four protocols against fake agents
cargo clippy --all-targets -- -D warnings
```

GitHub does both for every change, on Linux (x86_64).

## Releases

A tag such as `v0.1.0`, the same as the version in `Cargo.toml`, builds [a release](https://github.com/alex-oleshkevich/debil/releases) for both
systems, with `debil-server-x86_64` for remote servers. The Linux program needs glibc 2.39 or newer.
GitHub signs where the files came from, and `gh` 2.49 or newer checks it:

```sh
gh attestation verify debil-*.tar.gz --repo alex-oleshkevich/debil
```

The macOS program is not signed by Apple. After a download with a browser, `xattr -d com.apple.quarantine debil` lets it start.

## Keys

They follow Zed. All of them can be changed under Settings, Keyboard shortcuts. Use Cmd instead of Ctrl on macOS.

| Key | Action |
|---|---|
| Ctrl+Shift+P, F1, Ctrl+K | Search commands, sessions and messages |
| Ctrl+N | New session |
| Ctrl+T, Ctrl+W | New tab, close tab |
| Ctrl+P | Open a file by name |
| Ctrl+Alt+O | Open a folder |
| Ctrl+Tab, Ctrl+Shift+Tab | Next, previous tab |
| Ctrl+Shift+N | New window |
| Ctrl+Alt+-, Ctrl+Alt+Shift+-, or Alt+Left and Alt+Right | Back, forward |
| Ctrl+1 to Ctrl+7 | Agents, Editor, Wiki and the other places |
| Alt+J | Next session that waits for you |
| Ctrl+? | Switch between agents and IDE |
| Ctrl+Shift+E, Ctrl+Shift+F | Files, find in files |
| Ctrl+Shift+G | Changes |
| Ctrl+Shift+D | Debugger |
| Ctrl+`, Ctrl+J | Terminal |
| Ctrl+Alt+B | Panels beside the conversation |
| Ctrl+\ | Split the group to the right |
| Ctrl+B | Sidebar |
| Ctrl+>, Ctrl+L | Add the selected text to the message |
| Ctrl+I | Describe code or a command |
| Ctrl+Alt+L | Copy a link to the session |
| Ctrl+. | Next mode |
| Ctrl+Alt+/ | Models |
| Alt+Shift+A, Alt+Shift+Q, Alt+Shift+X | Allow, always allow, reject |
| Ctrl+Shift+Backspace | Stop the agent |
| Ctrl+Alt+D | Mark as done |
| Alt+Up, Alt+Down | Previous, next session |
| Ctrl+, | Settings |

In the editor:

| Key | Action |
|---|---|
| Tab, Ctrl+Right | Take the suggestion, or its next word |
| F12, Alt+Shift+F12 | Go to the definition, find uses |
| F2 | Rename |
| Ctrl+Shift+O, Ctrl+G | Go to a symbol, go to a line |
| Ctrl+Alt+V | Paste, fitted to the file |
| Ctrl+Shift+I | Format |
| Ctrl+/ | Turn lines into comments and back |
| Alt+Up, Alt+Down | Move lines |
| Ctrl+Alt+Shift+Up, Ctrl+Alt+Shift+Down | Copy lines |
| Ctrl+Shift+K | Delete lines |
| F8, Shift+F8 | Next, previous problem |
| Ctrl+. | Quick fixes on a problem |
| Ctrl+[, Ctrl+] | Indent less, more |
| Alt+H, Alt+L | Previous, next file the agent changed |
| Alt+., Alt+, | Next, previous part of the changes |
| Alt+Y, Ctrl+Alt+Z | Accept, reject a part |
| F5, Shift+F5, F9 | Debug or go on, stop, breakpoint |
| F10, F11, Shift+F11 | Next line, into the call, out of it |
| Alt+Shift+T | Run the tests |

In the browser Ctrl+F searches the page, Ctrl+P prints it into a file, and Ctrl with +, − and 0 changes its size. A right click on the back button shows the history.

In the terminal most of these go to the shell. Ctrl+I, and Ctrl+L with a selection, do not.

## Starting it

```sh
debil ~/projects/app            # a new session in this folder
debil me@server:/home/me/app    # on a server
debil docker:NAME:/work/app     # in a running container
debil debil://session/ID        # a session, from Ctrl+Alt+L
```

If a window is open, it is used. `debil --mcp` is for agents: the app starts it to hand them its browser and other tools.

A remote MCP server that wants a sign-in gets a button for it. If the server does not let programs register by themselves, add
`"oauth": { "clientId": "…", "callbackPort": 8123 }` to its entry; `clientSecret`, `scopes` and `resource` go there, too. Other names
for them, such as `oauthClientId`, work as well. In all entries `${NAME}`, `${NAME:-other}` and `${file:~/key}` stand for a variable and
for what is in a file. Servers that you add for yourself in one project go to `.debil/mcp_config.local.json`, which is kept out of git.

## Files

| Path | Content |
|---|---|
| `~/.config/debil/settings.json` | Settings and agents, without keys |
| `~/.config/debil/rules.json` | Permission rules |
| `~/.config/debil/acp/registry.json` | Your own ACP agents, in the format of the public registry |
| `~/.local/share/debil` | Sessions and worktrees |
| `.git/debil-undo` in a project | Files that Reject or going back replaced, for 30 days |

`DEBIL_CONFIG_DIR` and `DEBIL_DATA_DIR` move them. `RUST_LOG=debug` prints what agents write to their error output.

## Code

`crates/core` has no user interface: agents, sessions, rules, storage and git. `crates/app` is the window.
A new kind of agent is one file in `crates/core/src/provider`, which turns its protocol into the events in
`crates/core/src/event.rs`.

## Known gaps

What was tried in the real window, and with what, is in [docs/LIVE-TEST.md](docs/LIVE-TEST.md). Open work is tracked in Denrei, [docs/issues](docs/issues) keeps older notes, and finished plans are in
[docs/history](docs/history).

**Not proven**

- Codex with a real model. It ran against a mock model server.
- macOS. GitHub builds it for a release, but runs no tests there, and nobody has used the window. See
  [what is known](docs/issues/macos-windows.md). Nothing was compiled for Windows.
- Remote servers far away or on a slow line, a laptop that sleeps, and arm64. A container on the same computer was used.
- On Wayland: a click on a notification, dropping files, input methods.
- Dictation with a real microphone and with the larger model.
- Effort and fast mode with real accounts.
- Pull requests with the real `gh`; a stand-in answered instead.
- Computer use, edits away from the cursor, Fusion and Adaptive with real models. A scripted one was used.
- [Computer use on KDE](docs/issues/computer-use.md). GNOME 48 was tried in a container.
- GitLab with a real server. A stand-in answered; Gitea and Forgejo were real.
- An ACP agent that wants a sign-in first. The question appears, but no sign-in was finished.
- Hosted OpenAI-compatible services. A local llama.cpp server was used.

**By design, for now**

- The sandbox is only for the built-in agent and only on Linux, and commands in it can still read your files. See
  [its limits](docs/issues/sandbox-for-api-agent.md).
- Rules do not bind Codex and ACP agents beyond what they ask about. An `Edit` rule also does not stop a shell command
  from writing the same file.
- Rules, skills and subagents of a project are told to API agents, Claude Code and Codex (which has no use for subagents). Agents over ACP only
  know what they find themselves.
- An agent never types into a shell or a prompt that Debil knows, and typing into another terminal app has a permission of its own. What such
  a program does with the keys, for example `:!command` in an editor, cannot be seen. Terminal apps do not run in containers.
  Only those that the built-in agent starts are in the sandbox.
- MCP sign-ins are renewed for the built-in agent. Others keep the token they were started with until the session is started again.
- Some ACP agents start in a mode that approves actions by itself. The app only replaces modes that approve
  everything, so look at the mode button.
- Programs an agent started itself can survive if the app is killed hard.
- Anthropic's terms for using a Claude subscription from other programs should be read before sharing this app. See
  [docs/issues/claude-terms.md](docs/issues/claude-terms.md).

What the original has and this does not is in [docs/issues/left-out-of-the-clone.md](docs/issues/left-out-of-the-clone.md).

## Licence

[BSD 3-Clause](LICENSE).
