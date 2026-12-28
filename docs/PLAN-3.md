# Third plan: the core is a server

Asked for on 2026-12-27: remote work built into the core, and a local folder is the same thing with the server in the same process.
**Approved on 2026-12-27. Steps 1 and 2 are done: `crates/core/src/server.rs` with what is below it, and `crates/core/src/calls.rs`. Step 3 is next.**

## Today

- Before step 1 the window owned the sessions: `Model` kept the list, the queue, approvals and transcripts, also of sessions on a server.
- `debil-server` runs agents and answers calls about files and git. It ends with the ssh connection, and a turn ends with it.
- Before step 2 local work took another way. About 60 functions begin with "is this path on a server?" and otherwise touch the disk directly.
- So some things work on this computer only: the tab for tests, and the browser, terminal app, emulator and debugger as tools of an agent.

## Goal

```
window ── Client ──┬── channel in the process ── Server   (this computer)
                   └── ssh ── socket ─────────── Server   (keeps running there)
```

- **One `Server` in the core** owns sessions, queue, approvals, transcripts, agents, files, git, terminals, tests and the debugger.
- **The window only has a `Client`.** It asks, gets numbered events and shows a copy. It does not know which kind of server it is.
- **On this computer** the server is part of the app, without a socket, a port or another program. It ends with the app, as now.
- **On another computer** it keeps running. Close the laptop, and the agent works on. A question waits; it is never answered by itself.

## Steps

Each one leaves an app that works, with all tests passing.

1. **Sessions move into the server.** `Session` stays as it is. The window sends requests in place of changing it, and applies the same events
   to its copy. Only the way inside the process exists at first. **Done.** With `DEBIL_LINES=1` the app sends every request and answer as a line of
   JSON, as it will to another computer.
2. **One way to files, git, search and pull requests.** The question "is this path on a server?" is asked in one place, by the client. **Done.**
   A table in each module names its functions, and both sides come from it. With `DEBIL_LINES=1` these calls are lines of JSON as well.
3. **The server on another computer is a daemon** (asked for again on 2026-12-28: whoever disconnects finds the work done, as in T3 Code). It has a socket only its user can open, and `ssh` starts a small program that connects to it.
   Transcripts live there. The window says which event it saw last and gets the rest. Every request has a number, so nothing is done twice.
4. **What was missing there:** tests, terminal, terminal app and debugger run on the server. The browser and computer use stay on the computer
   of the person, and the server asks for them over the same connection.
5. **Old sessions on servers** are copied over on the first connection. The copy here is only removed when the one there was read back.

## Kept

- Every feature, ssh and containers, the paths such as `/ssh:me@server/home/me/app`, and the format of the sessions on disk.
- Rules stay with the person and are sent along. While nobody is connected, the server uses the last ones it got.
- API keys are only held in memory there. After a restart of the server, a session with a key waits for the window.

## How it is checked

- The tests of the providers run twice: over the channel, and over lines of JSON. What only works inside the process fails there.
- Live, against `sshd` in a container: the connection is cut during a turn, during a question and during an edit; two windows; the server is
  killed; an app and a server of different versions.

## Risks

- **`model.rs` changes most.** The redesign works in `shell.rs`, `pane.rs`, `rail.rs` and `editor.rs`, so both can go on at the same time.
- **The window must not wait.** It draws from its copy, also when the server is slow.
- **A server that keeps running** needs an end: without sessions at work and without a window it stops after a while.
- **systemd** may end it at logout. Then the session says so and goes on with the next message, as today.
