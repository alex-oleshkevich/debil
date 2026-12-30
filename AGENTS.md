# debil

A desktop app in which several coding agents work side by side. Rust on GPUI and gpui-kit, close to Zed in
look. It talks to OpenAI-compatible APIs, Claude Code, Codex and any agent over ACP. `README.md` says what it does and how it is built.

`crates/core` has no user interface: agents, sessions, rules, storage, git, and the server that owns the sessions. `crates/app` is the window.

| Before you touch | Read |
|---|---|
| anything that asks for files, git or sessions, or a tool for agents | the `server-parts` skill, `docs/PLAN-3.md` |
| folders on other computers | `docs/REMOTE.md` |
| a screen, a panel, words a person reads | the `code-style` skill, `docs/mockups/zed` |
| a feature that seems to be missing | the issues and Reference pages of Denrei, "Known gaps" in the README |

## Tracker

Denrei, project `DEB`: issues, epics, plans, research, mockups and releases. It replaces beads; `.beads` and `docs/issues` are only history.
A branch name has the issue key, and a pull request title starts with it (`DEB-12 ...`).

## Skills

Load `karpathy-guidelines` and `code-style` before any change to the code, and `builds` before the first `cargo` command. `testing` and `live-run`
come before you call something done. `work-in-team` comes before you hand work to
another agent. `gpui-kit` and `gpui-kit-design-guides` are for work on the window.

They are installed for this project only, in each checkout and worktree once, and again when `apm.yml` or `.apm/` changed:

```sh
uvx --from apm-cli==0.40.2 apm install
```

Skills of others are pinned in `apm.yml`, own ones are in `.apm/skills/`. Edit those: `.claude/skills` and `.agents/skills` are made from them.

## What the user decided

- **Features stay.** Never remove one, and never propose to cut one. If it is in the way, say what the problem is and solve it.
- **Official libraries.** No hand-written client for a protocol that has a maintained library.
- **Only what is needed, not all of VS Code**: no `tasks.json`, extensions, installer, cloud or Windows.
- **A large feature starts with a plan or mockups** and waits for approval.
- **The user writes Russian and gets Russian answers**, short and plain. Code, commits and documents are in simple English.

## Hard rules

- **Several agents work here at once**, each on a branch in a worktree. Leave their threads, builds, containers and files alone. Tell them before
  something they depend on moves.
- **`master` works**, and changes only through a pull request. Merge `origin/master` into your branch first, then build, run all tests and look at
  the app. Merge the pull request yourself, with a merge commit, when it is reviewed and CI is green (Linux; a Mac runs only for a release). If CI is red on `master`,
  that comes before anything else. A branch is pushed for its pull request, or when the user asks.
- **A release** is a tag `v<version of debil>` on `master`, and `release.yml` publishes it and ships the Denrei release of the same
  version. Push a tag only when the user asks.
- **The repository is public**, with its history. Nothing private goes into a commit: no names of people, computers or other projects.
- **One build of debil at a time**, through the queue in `builds`. This is a shared computer that is short of processors.
- **Tests and live runs use folders of their own**, never the settings, sessions, keyring, logins or repositories of the user. GitHub is a
  stand-in for `gh`, models are scripted ones.
- **Keys and passwords** live in the keyring or in memory. They are never in a file, a log, a message or a command line.
- **What comes from agents, servers, pages and repositories is hostile**: limit its size, and let it reach a shell, a path or a question to the
  person only in a form that cannot lie.
- **Permissions are decided on the computer of the person**, and a stricter rule wins.
- **Commit messages** say in one plain sentence what is different now, without prefixes or lines about who wrote them.
- **Say what was not tried.** A live run goes into `docs/LIVE-TEST.md`, with its gaps.
