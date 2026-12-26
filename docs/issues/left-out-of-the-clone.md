# Parts of Devin Desktop that are left out

**Need a hosted service:** cloud agents and their machines, handing a session over to them, sharing conversations by link,
team administration. A server of your own works instead, see [REMOTE.md](../REMOTE.md).

Extensions, `tasks.json`, `launch.json`, CMake and Makefile tools were not wanted.

**Not started**

- Integrations with issue trackers and chat.
- A terminal of its own for the agent, with the aliases and variables of your shell. It runs commands without one.
- A script that an automation runs before it starts.
- The sandbox for the built-in agent on macOS, a list of allowed domains for it, and a sandbox that grows with an answer.
- Computer use with a setup for macOS and Windows.
- A search on the web for the built-in agent. It can read pages, but needs a service to find them.
- Settings in Devin's `config.json` other than `read_config_from`, `hooks`, MCP servers and `permissions`: model, theme, keys, proxy,
  attribution, ignored files. They have their own place in the settings of the app, or none.
- `permissions.allow` in the settings files of a folder. Only `ask` and `deny` count there, because somebody else may have written it.
- Project folders that are found by `.jj` instead of `.git`.
- MCP servers from `.mcp.json` and `.cursor/mcp.json` for agents other than Claude.
- ACP: subagents with a conversation of their own, the agent's list of old sessions and deleting them, signing out, asking for the sign-in state,
  a system prompt from us, sound, and text that is not saved yet when an agent reads a file.
- Dev containers: opening ports (`forwardPorts`, `portsAttributes`), `customizations`, `shutdownAction`, dotfiles, a choice of the compose program,
  switching off lifecycle commands, a list of all dev containers, and a hint to build again after the settings changed.
- WSL. There is no Windows version.
- The editor does not follow the place an ACP agent works at.
- Plugins: `optionalPlugins` and `forbiddenPlugins`, plugins that a project names in its `.devin/config.json`, their logo and author.
- An index of the code for searching by meaning.
- MCP servers that start in the background before the first message, and switching them for Claude Code and Codex during a session.
- Plans of other sessions in the `@` menu.
- The debugger as a tool for agents on a server. The person can debug there.
- In the debugger tool of agents: threads, changing a variable, and the choice of exceptions to stop at.
- A list of the programs that were downloaded to a server, and removing them there.
- WebSockets of a page on a server whose port had to be changed here.
- Moving elements in Design Mode.

**Smaller than the original:**

- An ACP agent's costs are only added up in US dollars.
- GitLab publishes a draft that somebody writes on its web page at the very moment a review is sent.
- Forgejo cannot resolve discussions from outside, and GitHub shows the first 100 discussions of a pull request only.
- A comment that is changed here keeps the hidden marks of bots, but at its end.
- The tokens of Codex' own subagents are not counted by themselves.
- The limit for the cost of a session can be passed by one request, which is broken off at once.
- Fusion uses its helper also if subagents are switched off.
- Undoing the agent's changes to a file keeps what you changed in it by hand between its turns, but not what you changed while it was at work.
- The lines between parts of a diff are grey, not blue. The kit does not let an app choose that colour.
- Icons in the file list have no colours.
- Time and tokens are shown for the last turn only, not for each earlier one.
- Agents work in a folder that is not trusted. Only the hooks and MCP servers that the folder brings stay off.
- Files copied in a file manager can be pasted on Wayland, not on X11: GPUI does not hand them over there. The + button adds them.
- Videos and Opus sound files are not played in the app but opened in another program. GPUI has no video player.
- A file opens in a tab of the Files panel, not in a tab of the window.
- The effort of a model can be set for Claude, Codex and OpenAI-compatible models that are known to have one, not for ACP agents.
- From VS Code and its relatives come font, theme and simple shortcuts. Shortcuts of two keys after each other, and those that only
  work in some places, are left out. Other editors are not read.
