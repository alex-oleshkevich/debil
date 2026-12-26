# Parts of Devin Desktop that are left out

**Need a hosted service:** cloud agents and their machines, handing a session over to them, sharing conversations by link,
team administration. A server of your own works instead, see [REMOTE.md](../REMOTE.md).

**Not started**

- Debugging and extensions in the editor. Integrations with issue trackers and chat. Design Mode in the browser, and its full developer tools:
  “Inspect” writes the element and its styles into the console.
- `tasks.json`, CMake and Makefile tools in the editor.
- An explanation by a model while the mouse rests on a name. Ctrl+Shift+Click and Ctrl+. give one.
- Buttons above functions and classes. Explain, refactor and describe are in the menu behind Ctrl+.
- The chat as context for Tab.
- A terminal of its own for the agent, with the aliases and variables of your shell. It runs commands without one.
- A script that an automation runs before it starts.
- Staging single files before a commit. You choose the files while committing.
- Subagents of the built-in agent that work in the background: every conversation would need its own queue of questions, and two agents
  would write the same files. They run one after the other, and a single one can be stopped. Nested and resumed subagents belong to it.
- The sandbox for the built-in agent on macOS, a list of allowed domains for it, and a sandbox that grows with an answer.
- Computer use through the accessibility tree, for single programs, on GNOME and KDE under Wayland, and with a setup for macOS and Windows.
- A search on the web for the built-in agent. It can read pages, but needs a service to find them.
- Prices and a fast mode for models, since other servers do not tell them.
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
- Taking or rejecting single parts of a change inside the editor. It colours the lines and works on whole files; parts are in the Changes tab.
- The browser as a tab of the IDE view, and the pointer of the agent on the page.
- Pages of a remote session: `localhost` in the browser is this computer.
- The diff of a pull request, and answering or resolving its comments. The button to GitHub opens it there.
- A list of all worktrees in the IDE view.

**Smaller than the original:**

- An ACP agent's costs are only added up in US dollars.
- Language servers are not downloaded. The app uses those that are installed, and says which one is missing.
- Pull requests work with GitHub only, through its `gh` program.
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
