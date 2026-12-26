# Limits of the sandbox for commands of the API agent

The sandbox exists on Linux, through Landlock (`crates/core/src/sandbox.rs`). What it does not do:

- **macOS and Windows.** There it cannot be turned on. macOS would need a Seatbelt profile.
- **Reading.** Commands can read every file you can read, except what a `Deny Read(...)` rule names outside the folders of the session.
  Landlock cannot take something out of a folder that is open, so for rules about files inside the workspace, or about a kind of file
  such as `**/*.pem`, commands ask first instead, and one that names such a file is refused.
- **Settings of git and agents.** The repository is writable so that commits work. A command that ran unasked and changed git hooks,
  programs in `.git/config` or settings of agents is followed by a question, and without a yes the old files come back.
- **UDP and local sockets** are only blocked by newer kernels (Landlock version 10 and 9). On older ones commands ask first, as
  without the network switch.
- **Single domains.** The network is on or off. Allowing some addresses needs a proxy that commands have to go through.
- **`Outside(...)` rules** say which commands leave the sandbox, as `sandbox.excluded` does elsewhere. They are not read from settings files.
- **Hooks and MCP servers** are not in the sandbox. They come from you or from a folder you trust.
