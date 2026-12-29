# Third plan: the core is a server

Asked for on 2026-12-27: remote work built into the core, and a local folder is the same thing with the server in the same process.
**Approved on 2026-12-27. All five steps are done: `crates/core/src/server.rs` with what is below it, `crates/core/src/calls.rs`,
`crates/core/src/serve/daemon.rs`, `crates/core/src/server/moving.rs` and `crates/core/src/lend.rs`.**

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
3. **The server on another computer is a daemon** (asked for again on 2026-12-28: whoever disconnects finds the work done, as in T3 Code). **Done.** It has a socket only its user can open, and `ssh` starts a small program that connects to it.
   Transcripts live there. The window says which event it saw last and gets the rest. Every request has a number, so nothing is done twice.
4. **What was missing there:** tests, terminal, terminal app and debugger run on the server. The browser and computer use stay on the computer
   of the person, and the server asks for them over the same connection. **Done.**
5. **Old sessions on servers** are copied over on the first connection. The copy here is only removed when the one there was read back. **Done.**

## Step 3 in detail

**On the server**

- One daemon for each person, `debil-server daemon`, in a session of its own (`setsid`) with a log file. It holds a lock, so there is never a second one.
- It keeps its sessions in `server/` below the data folder, apart from those of a desktop app that the same person may use there.
- The socket is in that folder, which only its user can open. `ssh … debil-server` connects to it, starts the daemon if there is none, and
  carries lines to and fro.
- **Versions.** The first line of the daemon says its version, the number of the protocol and whether it is needed. A front of another version lets
  an idle daemon end and starts its own. One that is at work stays if it speaks the same protocol. Otherwise the person is told to wait.
- **It stops by itself** after half an hour without windows, work, queued messages and automations that are switched on.
- **ssh keys that are lent** come through a link that each new connection points to its own socket.
- Several windows may be connected. Each gets everything; an answer goes only to the one that asked.
- What happens without a window is kept: messages for the person wait for the next one, and a session is unread.

**In the window**

- `Client` knows which computer a session, a space or an automation is on, and sends each request there. `Model` sees one list.
- **Sessions in a container stay in the app**, as those of a local folder do. A container is on this computer, and what is in it is lost when it is
  built again. Its agents still run inside.
- The last known list of every server is kept here, so it can be seen without a connection.
- At the start it connects to servers with sessions that are not done, but only if ssh needs no password. Otherwise the first click connects.
- After a loss it tries again by itself. Meanwhile the session says that the agent goes on there.
- **Nothing is done twice.** Requests have numbers, the server says which ones it got, and only the others are sent again. If the daemon was started
  anew in between, a message comes back to the message box in place of being sent again.
- On a new connection each session comes as it is now, and the transcripts that are open. That is simpler than sending what was missed, and cannot drift.
- Keys go only to servers where a session of that agent is told to work, and stay in memory.
- Pictures of a message are sent along. Those in a transcript there are fetched when they are shown.

Short questions, such as a commit message, stay bound to the connection.

## Step 4 in detail

How it was before this step, for a folder on a server:

| Part | The person | The agent |
|---|---|---|
| Terminal | works, ends with the connection | runs commands of its own |
| Tests | only in the terminal, the tab does not show them | runs them as commands |
| Debugger | works, ends with the connection | does not have it |
| Terminal app | "Not on this computer" | does not have it |
| Browser, emulator, computer use | belong to this computer | does not have them |

Each part has a `Hub` already, which the window and the agent share. It moves into the server, and the window gets a copy, as with sessions.

1. **Tests.** The server runs them and tells the window each result and what is printed. A run goes on without a window.
2. **Terminal app.** The program runs beside the agent, which gets the tool for it. The window gets what the program writes and draws it by
   itself. A window that comes back gets the screen as it is now.
3. **Debugger.** The hub moves whole, with the breakpoints of the folders there. The agent gets the tool.
4. **Terminal.** The shell belongs to the server and stays when the connection ends. The last megabyte of output comes back with it. It ends when
   its tab is closed.
5. **Browser, emulator and computer use.** The agent there gets the tools, and the server asks the window to carry them out on the computer of the
   person, with the same questions and rules as for a local session. With no window the agent is told so and goes on without them. Of several
   windows the one that sent the last message is asked. The browser sees `localhost` of the server through the ports that are passed on already.

Whether an agent there may do that is decided and asked on the computer of the person. A server that somebody has taken over could claim any answer.

The server counts as needed while tests, a debugger or a terminal app run. An open terminal alone keeps it for a day.

## Step 5 in detail

- With each connection the sessions that are still kept here move, one after the other. One that is at work moves when its turn is over.
- The transcript, the pictures in it, the plan and the queue are sent. What the agent knows is on the server already.
- The server reads back what it got. Only when it lists the session, the copy here is removed. If anything fails before that, the session
  stays here and works as before, and the next connection tries again.
- What a person asks of a session while it moves waits until it has arrived.
- Copies of the project in which subagents work stay where they are, since git would lose them otherwise.
- A workspace goes along with its name, and leaves the list here when no session needs it.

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
