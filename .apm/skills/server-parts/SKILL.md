---
name: server-parts
description: How the window, the server that owns the sessions, and other computers fit together, and what to add so that a feature works for a folder on a server too. Use when adding or changing anything that touches files, git, processes, sessions or tools of agents, or when something works locally but not over ssh.
---

# The server and its windows

Sessions and everything agents do belong to a server. Locally it runs inside the app, for `ssh` it is `debil-server` as a daemon there. The window
asks and shows a copy, and cannot tell the difference. `docs/PLAN-3.md` has the reasons, `docs/REMOTE.md` what a person sees.

## Which way

| What you add | How |
|---|---|
| a function on files, git or programs of a folder | a line in the `calls!` table of its module. The work goes into its `here` part, which only knows this computer |
| something a person does to a session | a variant of `server::Do`, answered in `server/turns.rs` or beside it |
| something a person asks of the server | a variant of `server::Ask` |
| something the window has to hear | a variant of `server::Told`, plain data that survives JSON |
| a thing that runs for long (a program, tests, a debugger) | its hub lives in the server, and the window gets a copy that is fed by `Told` |

## Rules

- **A path says where it is**: `/ssh:box/home/me/app`, `/docker:name/...`. Only `calls.rs` and the client look at that. A path from another
  computer is never opened with `std::fs` in the window.
- **Nothing slow on the thread of the window.** It asks, and gets the answer in a task.
- **A connection may end anywhere.** Requests have numbers and are done once. A window that comes back is told the state, not the steps it missed.
  Say what happens to your feature without a window, and test it.
- **Several windows** may be connected. A question is asked where it can be answered, and goes away everywhere once it is.
- **An older program on the other side** has to be able to read what you send. New fields get a default.
- **A copy from a socket into the input of a program** needs a loop of its own. `std::io::copy` splices, and holds the pipe until more comes.

A feature is done when its test in `crates/core/tests/server.rs` passes in all three ways.
