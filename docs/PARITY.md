# Compared with the documentation of the original

Every page of its documentation about the desktop app, its local agent and the files they share with the command line was read sentence by sentence
(December 2026). The first comparison found about 510 statements that held, 280 where debil did something else and 370 that were missing (pages overlap,
so many are counted twice). Most of both were built since. This page says what is **still** different or missing. The reasons are in
[left-out-of-the-clone.md](issues/left-out-of-the-clone.md), what was tried by hand in [LIVE-TEST.md](LIVE-TEST.md).

"Cloud" stands for what needs their service or an account there. It is not built, and nothing in the app pretends to do it.

| Page | State | Still different or missing |
|---|---|---|
| introducing, getting-started, install | built | Archives for Linux and macOS come from GitHub, without an installer. On macOS only the tests ran, Windows was never tried. Imports font, theme and simple shortcuts of VS Code, Cursor and Windsurf, not extensions |
| agent-command-center | built | Cloud: agents of others, handing over. Sessions are not locked while an agent works; a message steers it or waits. One setting for sorting and grouping, a filter for each workspace |
| controls | mostly cloud | Rules, skills and hooks for the whole computer are read from `/etc/debil`. Policies of an organization are cloud |
| local agent/overview | built | No list of domains for the network of the sandbox. Agents work in a folder that is not trusted, without its hooks and servers |
| local agent/modes | built | Plans lie in the data folder of the app instead of `~/.debil/plans`. An extra mode "Autonomous" is a level of the sandbox here |
| local agent/permissions | built | An Ask rule always asks, also inside of the project. `permissions.allow` in a file of the project does not count, since others may have written it. One mode that asks before each edit is a rule (`Ask Edit(**)`) |
| local agent/worktrees | built | Lie in the data folder of the app |
| local agent/customizations | built | See the rows on the command line below |
| local agent/computer-use | built (Linux) | Through the accessibility tree first, by pictures and coordinates where that is not enough, for one program or for all. GNOME and KDE ask once through their portal. One program can only be kept to through the tree, so there is no mouse in that mode. KDE, macOS and Windows were not tried |
| fusion, adaptive | built | No recommended pair. Tried with scripted models only |
| models | built | Claude, Codex, ACP agents and every OpenAI-compatible server instead of their list. Prices come from models.dev and are marked “≈”; a model that is not there says “no price known” |
| acp, acp-custom | built | No conversation for subagents of the agent, no list of its old sessions, no signing out |
| browser | built | Design Mode changes text, colours, sizes and spacing, but does not move elements. A page of a remote session reaches `localhost` there, except WebSockets when the port had to be changed |
| quick-review | built | Nothing that was found |
| changes, git, pull requests | built | GitHub through `gh`, GitLab and Gitea or Forgejo with a token. Forgejo cannot resolve discussions from outside. More than 100 discussions on GitHub are not shown, and the app says so |
| ai-commit-message | built | From what is staged, or from everything if nothing is |
| tab, autocomplete | built | Needs a model that you name |
| command | built | Buttons above functions for Explain, Refactor and Describe, and for running or debugging a test |
| terminal | built | The agent runs commands without a terminal, so aliases of the shell are missing. "Explain" and "Fix", Ctrl+I and "Add to chat" are there |
| context-awareness, fast-context, ignored files | built | No index for searching by meaning: a subagent with the fast model searches. `.debilignore`, `.codeiumignore`, `.windsurfignore` and the global one are read |
| remote-indexing | cloud | |
| codemaps | built | Sharing is cloud |
| deepwiki | built | Made by your own agent, for the project and for a symbol |
| advanced (ssh, dev containers) | built | No WSL, no Windows servers. Dev containers: no `forwardPorts`, `customizations`, dotfiles. Not on a server |
| csharp-cpp, recommended-extensions | partly | Language servers and debuggers (Python, Rust, C, C++, JavaScript) are downloaded after a yes. No extensions, no `tasks.json`, no `launch.json`, no CMake: they were not wanted |
| previews, cascade | built | Old names of the browser and of the local agent. Dictation runs on this computer (Whisper) instead of a service |
| chat, plugins for other editors | not wanted | They are about JetBrains, Eclipse, Visual Studio and VS Code |
| enterprise-policies, guide-for-admins | cloud | |
| troubleshooting | built | Report without secrets, logs of each server and connection. Proxy and certificates come from the environment |
| releases, changelog | built | What was announced there and concerns the local app was compared too. Missing: spelling, `files.exclude`, videos inside of the app |
| cli: rules, skills, hooks, MCP, plugins | built | `optionalPlugins`, `forbiddenPlugins` and plugins named by a project are missing. Servers start with the first message, not before. The list of servers of a session works for the built-in agent only |
| cli: configuration | partly | From `config.json` come hooks, servers, permissions and `read_config_from`. Model, theme, keys, proxy and attribution are settings of the app |
| cli: subagents | built | In the background, at the same time, nested and resumed; those that change files work in copies that are merged. A profile of your own, its tools and its model work |
| cli: sandbox | partly | Linux only. The network is all or nothing. It does not grow with an answer |

## Better than the original

- Works with your own accounts and models, and with folders on a server of yours over ssh. Nothing goes to a service of ours.
- A way back everywhere: rejected changes, files put back, removed worktrees and "Done" can be undone.
- One key for each question; a question can also be answered in the list, in the tray and in the notification of the system.
- Shows only the changes of the agent of this session, also when several work in one folder, and warns about it.
- Native window: no browser engine for the interface, menus, tray, keys that can be changed.
