# Live test

## Terminal apps with agents over ACP, 29 December 2026

The debug build of GitHub for the common branch, in a container with Ubuntu 24.04 under Xvfb, injected mouse and keyboard. Seven agents as they are
published, each with a scripted model of 16 steps: start a program in the tab, press keys, type, click, wait, read the screen, change its size until
the program crashes, start it again, stop it, quit it, and ask for an action that does not exist.

| Agent | The 16 steps | Also tried |
|---|---|---|
| Claude, Codex | all | the person takes over: keys, text and clicks are refused, reading and waiting are not; handed back, the agent goes on |
| Grok, Muse | all | the same, a key of the person in between, Stop while a question is open, the next message |
| Qwen Code | all | an answer with a long text in a narrow chat |
| OMP | all; it calls our tools as commands, and they are shown as such | |
| Muse in a folder it does not trust | it has none of our tools, and the person is told so once, after 20 seconds | a first turn that is shorter: told after the second |

The app was closed while Grok waited for an answer and started again: the question was still there, and after "Allow" the agent went on.

An older release build was tried with real models of Claude and Codex over ACP: both found two bugs in a terminal program, repaired them and showed
the result in the same tab. There "Reject" was tried with Grok too, for our question and for its own.

Found and fixed: calls of our tools had the names and the JSON of each agent instead of words. Muse was silent about the tools it did not take. An
answer that an agent offers was cut in a narrow chat, and characters that hide were not shown in it.

Grok, Qwen Code, Muse, Codex and Claude ask by themselves before debil asks, so many steps have two questions.

On 30 December the builds of GitHub after the review were tried with a stand-in agent that asks in bad ways:

| What the agent does | What the person sees |
|---|---|
| asks for `ls` and puts `rm`, a variable and `sandbox: false` beside it | "It also asks for …" with all three, above the command. Now, with two commands in one call, the whole call as it came |
| asks for an edit and shows no change | "did not show the change", and what it sent |
| offers 29 answers of several lines, with characters that hide | a list that scrolls, the characters as numbers, "Reject" always below it; the refusal arrives |
| offers five short answers | one row, as before |
| a call fails after it told how far it got | both, how far it got and why it failed |
| does not connect to our tools | the warning once, after the first whole turn that ends 20 seconds or later after the start |

**Not tried:** the new build with real models; the seven agents again after the review; the question for typing with the computer, which has
only tests; OpenCode, which hangs by itself; Antigravity beyond its sign-in; a finished sign-in of an agent; an
agent over ACP on a server; the window on macOS, where only the tests ran.

## Smart and "Always allow", 29 December 2026

The debug build of GitHub for the common branch, in a container with Ubuntu 24.04 under Xvfb, injected mouse and keyboard, a scripted model that
also plays the reviewer of Smart, and a small agent over ACP. The folder had a program named `ls` that leaves a file behind when it runs.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Smart | `git status` runs unasked, `./ls` goes to the reviewer and runs only after its "SAFE" | the reviewer cannot be understood or says "ASK": the person is asked |
| A variable in front | `PATH=bin ls` always asks the person and never the reviewer | rejected: the trap did not run |
| A page at `[::1]` | "Always allow" is saved, and the next page there is not asked about | the app started again: the rules can be read. Another address still asks |
| The whole folder | "Always allow" is saved as `Read(**)`, and a file in it is not asked about | `/etc/passwd` still asks |

Found and fixed: the question about the folder itself was "Read ?", and its menu spoke of "this file".

**Not tried in the window:** Smart with a real model, rules for a folder on a server, macOS.

## The tools on a server, 29 December 2026

Step 4 of [PLAN-3.md](PLAN-3.md). The real window under Xvfb, debug build, injected mouse and keyboard, a scripted model, a real Chromium, and a
container with a real `sshd`. The connection was cut by killing `sshd` and refusing new ones.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Tests | pytest there, with the tree, the times and the output | |
| Terminal app | runs there, and the agent reads its screen after a question; colours, wide characters, a part that scrolls, keys of the person | cut: it runs on, and the screen and the open question are back |
| Debugger | Python: breakpoint, variables, on to the next stop | cut while it starts and while it is stopped: it is still there and goes on |
| Terminal | a shell there | cut for 20 seconds: no line of the output is missing |
| Browser | a page of `localhost` there and one of the internet, shown here and read by the agent | "Reject"; cut during the question: the agent is told and finishes without it |
| Computer use | list of screens and a screenshot, each after a question here | switched off here: the agent does not get the tool |
| After an update | a list of the server that the version before kept: its sessions are there without a connection, then connect, an agent and a terminal | before the fix the list was empty and the allowed agents were forgotten |
| Two apps | both show the debugger and the terminal app; the browser and its question are only where the last message was written | |

Found and fixed: without a shared ssh connection, pages of `localhost` never loaded, because the request stayed on this computer until the browser
sent more. The question for a tab without a page read "Use the browser on ?". A new app did not understand an older server that was at work, since
both used the same number for what they say. All but the questions, computer use and the emulator was tried again with the programs that GitHub built.

**Not tried in the window:** the Android emulator, clicks and typing with computer use from a server, a server far away, real models.

## The new window: one column, tabs and splits, 28 and 29 December 2026

What was agreed on in [mockups/zed](mockups/zed). The real window under Xvfb with a software renderer, release builds, injected mouse and keyboard, a
scripted model.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Panels | a tab dragged to a side, Ctrl+\ to split, the terminal, the tests and the debugger below | the app started again: the same arrangement is back |
| Files | a tab for each, beside the conversation or another file; the list on the left shows the one in front | closed with unsaved text: it asks first, and saves |
| Left column | sessions, files and search, one at a time or none | |
| Debugger | debugpy downloaded after a yes, a breakpoint, a step, an expression, the output | an error that nobody catches, in a file whose tab was closed: it opens at the line |
| Tests | unittest: the tree and the output | |
| Terminal apps | 13 scenarios of an agent, Claude and Codex, 63 combinations of keys | the program crashes while the agent types |
| Android | the tab with a stand-in for the emulator, and the note about a crash in a panel 320 pixels wide | |
| A folder on a server | connect, an agent that works there, its changes, a terminal, a file in a tab of its own at the first click | the connection cut while a command waits to be allowed, "Connect", then allowed; a click on a file without a connection: it says why; the app started without the server |
| Narrow conversation | rows without room wrap | the narrowest there is |
| Themes | light and dark | |

Speed, processor time of the main thread for 120 keys, before the files got tabs of their own and after: 2.1 and 2.1 seconds in the message box, 2.5
and 2.2 in a file.

Found and fixed: "Worked for…", the buttons above the message box and the line about a lost connection were cut in a narrow conversation. The first
click on a file that an agent named did nothing when the file is on a server.

**Not tried in the window:** a graphics card, a debugger or tests on a server. In panels narrower than about 190 pixels "Mark as seen" below a file is
still cut.

## The emulator tab with a real Android, 29 December 2026

Until now the tab had only been seen with a stand-in for the emulator. This time debil itself started the emulator of the Android SDK (37.3, Android
16) in a container with `/dev/kvm`. The real window under Xvfb, injected mouse and keyboard, a scripted model. What Android got was read from Android:
`getevent`, `dumpsys`, `uiautomator`.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Start and stop | from the list, with the live screen while Android starts | an emulator that hangs at the start: Stop ends it in half a minute |
| Mouse | press, drag, the same on a device that lies on its side | |
| Keyboard | letters, Backspace, Enter, Delete, arrows, Home, End, Page Up and Down, Escape, a letter that is not on a US keyboard | |
| Log and crashes | the log of all apps, real crashes and apps that do not respond | |
| Agent | asks first, starts an app, reads the screen, presses by name, takes a picture | the person takes the screen over: the agent waits, and goes on after "Hand back" |

Found and fixed: on a device without a hardware keyboard Back, Home and Recent did nothing, for the person and for the agent. The emulator drops keys
for such a device without an error, so they go through adb now. Tried again with the program from GitHub on such a device: each button sends its
key once and does the same as the key sent by hand, also when the agent presses Back.

**Not tried:** a graphics card (all was drawn by the processor), long text that is not Latin, installing an app, a crash of an app of one's own.
Tab leaves the screen for the buttons of debil, so it does not reach Android from the keyboard. The computer was overloaded, so nothing was learned
about speed.

## The server on another computer keeps running, 28 December 2026

Steps 3 and 5 of [PLAN-3.md](PLAN-3.md). The real window under Xvfb, debug build, injected mouse and keyboard, a scripted model, and a container
with a real `sshd`. The connection was cut by killing `sshd` and refusing new ones.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| A turn | goes on without the window, and the whole answer is there afterwards | cut in the middle, the app started again without a connection |
| A question | waits, and the command runs once it is allowed | cut right after the message was sent |
| Messages | | sent without a connection: it is back in the message box |
| The server | | killed during an answer: the session says so, and the next message works |
| Versions | an older server without work makes room for a newer one, and its sessions are there | |
| Two apps | both show the same answer while it is written | |
| Older sessions | one that was kept on this computer moved, all 30 events of it | no connection at the start |
| The list | the sessions of a server leave it and stay there | |

Found and fixed: a message about a lost connection stayed after it was back, also on the start page. The branch and the changed files were missing
in a window that came back. The kept list was not written while an agent was writing. An empty page did not say why it is empty. Tabs of sessions
that left the list said "Session deleted".

**Not tried in the window:** a server far away, a laptop that sleeps, real models, an older server that is at work.

## One way to files and git, 28 December 2026

The second step of [PLAN-3.md](PLAN-3.md). The real window under Xvfb, debug build, injected mouse and keyboard, a scripted model, everything as JSON.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Editor | open from the list and by name, save, overwrite, "Save" while closing | someone else changed the file, unsaved text in a file that is closed |
| Search | text in all files, with the line | |
| Worktree | a session in a new one, its changes, stage a file, commit | no name for git, which is shown as git says it |

**Not tried in the window:** the same on a server over ssh (`crates/core/tests/host.rs` does that without a window), pull requests.

## Sessions in a server inside the app, 28 December 2026

The first step of [PLAN-3.md](PLAN-3.md). The real window under Xvfb, debug build, injected mouse and keyboard, a scripted model. Every request of
the window and every answer went through JSON, except in one of the starts.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Messages | send, join a turn, queue, change and remove what is queued, Resume | no model chosen, Stop in the middle, the app closed while the agent works |
| Questions | a command that is allowed | |
| Changes | Reject, Undo, Mark as seen, counts in the list | |
| Sessions | side chat with `/btw`, duplicate, rename, delete, restart with a long conversation | |
| Automations | one that is due starts in a worktree of its own | a damaged `automations.json` |

**Not tried in the window:** Arena, Quick review, sessions on a server over ssh, real models.

## Tests, Go and the list of pull requests, 27 December 2026

The real window under Xvfb with a software renderer, debug builds, injected mouse and keyboard. **The agent was a scripted model and `gh` a
stand-in**: neither a real model nor GitHub was used.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Tab "Tests" | `go test`, pytest, unittest and `node --test`: tree, output, filter, only the failed ones, again, to the line | foreign command, missing file, syntax error, a test that hangs and is stopped |
| Run and Debug above a test | pytest without a language server, Go; the result beside it | |
| Debugger for Go | by hand and by the agent: breakpoints, steps, variables | |
| Debugger as a tool | Python, JavaScript, C, Go, Rust, pytest | crash, endless loop, wrong commands, a person who refuses |
| Open pull requests | list, switch to the branch, diff, comment on a line, "Request changes" | not signed in, empty list, an answer that is no JSON, files that are not saved |

**Not tried:** Vitest, Jest and Playwright in the window, GitHub with the real `gh`.

The button "+" beside a line of the diff covers about 5 pixels of the code. It is drawn by the kit, which has no setting for it.

## Second plan, 26 December 2026

The six stages of [PLAN-2.md](history/PLAN-2.md): the normal way and the ways each can fail, in the real window with screenshots. X11 (Xvfb with a software
renderer), debug builds; computer use also on GNOME Shell 48 under Wayland, in a container without a graphics card. **The agents were scripted
models**: this tests the program, not how well a model works. Two other models read the whole change twice before.

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Prices | per answer, session and subagent; a limit; prices beside the models | a model without a price, a limit that is reached |
| Staging | files, parts, lines, commit of what is staged | a locked index, a conflict, something staged elsewhere meanwhile |
| Gitea and Forgejo (real servers in containers) | sign-in, diff, discussions, answers, reviews, approval | wrong token, new commits meanwhile, no keyring |
| GitLab | against a stand-in only | draft of somebody else, refused approval |
| Subagents | at the same time, in the background, nested, resumed, merged | same lines changed twice, one that fails, stopped while at work |
| Downloads | basedpyright, debugpy, CodeLLDB and js-debug from their real sources, each after a yes | no network, cancelled |
| Debugger | Python, Rust, JavaScript: breakpoints, conditions, steps, variables, exceptions, the test at the cursor; the tool for agents | wrong program, missing file, build error, program that ends early |
| Accept and reject in the editor | by mouse and keys, Undo and Redo, breakpoints that follow | file changed meanwhile |
| Browser | Design Mode, developer tools, tab in the editor, pointer of the agent, picture into the message | unreachable page, wrong value, no browser |
| `localhost` of a server | page and its requests from a container without a network, over ssh | unknown host key, a port nobody listens at |
| Computer use on GNOME | reading a program, pressing by name, clicks at the right place, typing, one program only, remembered permission | question cancelled, shared without control, Stop during an action, switched off meanwhile |
| Windows | one session in two windows with the same drafts, a window of 760 pixels | |

What only the real GNOME showed, all mended:

- No button of a GTK 4 program could be pressed by name: a library asks for a property under a wrong name.
- The small Stop window took the keyboard from the program the agent was typing into.
- Sharing the screen without “Allow Remote Interaction” was remembered, and every later step failed without a new question.
- Letters that the keyboard layout lacks were dropped, and the agent was told that all was well.
- An agent could have read the question of the desktop about its own permission, and pressed the button.

Others that would have hurt:

- A project could choose the program that runs as `cargo` when targets for the debugger are looked for, which asks nobody.
- Deleting a session could delete the work of a subagent, if its project had been moved.
- A subagent that only reads could set one to work that writes.
- A locked index emptied the list of changes and spoke of conflicts.

**Not tried:** GitLab with a real server, GitHub with the real `gh`, KDE, several screens, real models with subagents, Fusion or computer use,
the debugger on a server far away.

## Third version, 25 and 26 December 2026

Every feature was gone through again, the normal way and the ways it can fail. Linux, X11 (Xvfb with a software renderer), debug builds,
the real window with injected mouse and keyboard; where it matters, with a real pointer. Wayland (Weston) has its own row.
**Most runs used scripted models and stand-ins** (a `/chat/completions` server, `codex app-server`, an ACP agent, `gh`), because only they
can be made to fail on purpose. The window and the agents' protocols are tested by that, not how well a model works.

**With a real model (Claude Haiku 5.5, signed in as usual):** an edit and a command with their questions, an answer with a diagram, plan mode with
a changed plan and Implement, three sessions at once, Changes, a written commit message, commit, Quick review with findings, a subagent, questions,
Stop during a command, the `claude` process killed and the session continued, a page opened and described in the browser of the app, effort "Low".

| Part | Tried and working | Ways to fail that were tried |
|---|---|---|
| Sessions | list, board, filters, search in titles and messages, folders by dragging, tabs, two beside each other, several windows, restart | no result, damaged files of the app, the same session opened twice, quitting while an agent works |
| Message box | `@`, `/`, queue, joining a turn, `/goal`, `/btw`, `/compact`, `/plan` | empty answer, HTTP 401, 429 and 500 with retries, "Try again" |
| Permissions | once, for the session, always; rules by form; commands changed by hand or by description; Smart; Bypass | Deny inside of `if`, redirections and `env`; broken `rules.json`; reviewer that does not answer; writing outside the folder |
| Changes and git | single parts and files, Undo and Redo, checkpoints, commit | file changed meanwhile, refused by a hook, merge conflict, another agent at work there |
| Pull request (stand-in for `gh`, real git) | open, draft, checks, comments, merge | refused form, refused push, failed checks, merge after somebody pushed |
| Arena, worktrees | two models, one kept, the other on its branch | setup script that fails, worktree removed with changes in it |
| Editor | Python, TypeScript, Rust; completion, rename, uses, quick fixes, formatting, Ctrl+I, Tab and the next edit, search in files | conflict on disk, taken names, a server that cannot read the project, a model that fails |
| Files of other kinds | tables, PDF, pictures (also larger, copied to another program), sound, Markdown, Mermaid | damaged ones of each kind; a film opens in another program |
| Browser | 20 actions of the agent and the menus of the person | missing page, refused port, `file://`, dialogs, another site, a browser that does not start |
| Terminal | several, a command from a description, Ctrl+C | ended shell |
| Codemaps, wiki, automations | made, followed, run on time | useless answer of the model, wrong time, run that waits for a yes |
| Rules, skills, workflows, hooks, plugins, subagents | read from the project and from home | wrong matcher, hook that hangs or refuses, unreadable skill, folder that is not trusted |
| MCP | tools, forms, sign-in with OAuth, several servers | server that does not start or comes later, missing variable, form declined |
| ACP and Codex (stand-ins) | questions of each kind, plans, pictures, subagents | agent that dies, broken picture, sign-in cancelled |
| Server over ssh (a container), dev container | sessions, edits, terminal, port, own part copied to it | changed host key, wrong password, no key, refused port, a cut copy, server part killed, git that does not trust the folder |
| Computer use | click, type, keys in another program, each with its question | Escape stops it, windows of debil are refused, a click outside of the picture |
| Voice | download, dictation through a virtual microphone | no microphone |
| Settings, shortcuts, tray, notifications | every page; answers from the notification | wrong values, taken shortcuts |
| Wayland (Weston) | own window buttons, moving, resizing, menus, `@`, terminal, editor, copy and paste | closing with an unsaved file |

More than a hundred faults were found by this and by reading the code against the documentation, and mended. Those that hurt most:

- Commands such as `rm` and `mv` ran without a question in Code mode with Claude.
- After most dialogs, and after moving the window, the keyboard went nowhere or into the wrong field.
- A session showed the changes of its neighbours in the same folder as its own.
- Whoever allowed computer use took the keyboard away from the other program, so nothing could be typed there.
- The turning circle drew the whole window 60 times a second.
- A page action called "run" was shown as "Listed the open pages".
- After GitHub refused a pull request, the form could not be sent again.

**Not tried, still:** Codex with a real model (no quota until 27 December 2026); the real `gh`; a server far away or on a slow line, a laptop that
sleeps, arm64; macOS and Windows; computer use on GNOME and KDE; a real microphone and the exact voice model; hosted OpenAI-compatible services;
a finished sign-in of an ACP agent; Fusion, Adaptive, Tab and computer use with real models; fast mode with a real account; on Wayland a
click on a notification, dropping files and input methods; the browser with its own sandbox.

## The parts from TASKS.md, 25 December 2026

Debug builds in the real window with injected input. X11 with Xvfb unless Wayland is named. **Most models were
scripted** again, so this shows that the parts work and not how well a model uses them. Real Claude Haiku used the browser and an MCP server.

| Part | Seen working | Not tried |
|---|---|---|
| Wayland (Sway) | window, menus, clipboard, pasted files, scaling, notifications appear, computer use, start with a folder | click on a notification, dropping files, input methods, voice with sound |
| Keyring | a key saved in gnome-keyring and read again after the app was started again | sign-ins of MCP servers kept there |
| Changes | reject one part of a file | |
| Browser as a tool | Claude (real) and Codex (mock model) through `debil --mcp`, console, requests, right-click history | ACP agents, in tests only |
| Several folders, pictures, copied session link | yes | several folders with a real Codex model |
| MCP | sign-in with OAuth, questions from a server, `@mcp:` | a server of a real company |
| Pull request | state, checks, comments to the agent, with a stand-in for `gh` | the real GitHub |
| Arena | two agents, one kept | |
| Sandbox | writing outside and the network are stopped, one command allowed outside | macOS, Windows |
| Edits away from the cursor | suggested and taken | a real model |
| Remote server, container, dev container | sessions, editing, terminal, language server, killed server | a far server, a laptop that sleeps, arm64 |
| Language servers | Python, TypeScript 7, Rust | Go, C and C++ |
| Mermaid, PDF | in answers and in files, also broken ones | |
| Computer use | question first, screenshots, clicks and typing in another program, refused in the app's own window | GNOME, KDE, several screens, scale other than 1, real model |
| Voice | download with progress and cancel, English word for word, Russian almost without mistakes, silence, no microphone | a real microphone, the exact model, speed on an idle computer |
| Hooks and plugins | off without trust, on with it, context, blocking; install from git, update, switch, remove | |
| Keys | always allow (Alt+Shift+Enter), Ctrl+Shift+P, `/plan` with a picture | |
| Rules and skills of other tools | CLAUDE.md, Cursor rules and `.claude/skills` in the lists | |

Speech took 5 to 13 seconds for 11 seconds of sound on a computer that was busy with other work.

**Bugs found on the way, all fixed**

- Thirteen reviews, one per feature, found over 100 problems. The worst three lost work: "Reject all" also removed changes from before the
  session, rejecting a renamed file deleted it, and removing a worktree left the session comparing with the wrong state.
- `/plan` with a text ended the app.
- On a server without the package `ca-certificates` the built-in agent reached no model at all, not even over plain HTTP.
- "Change more…" on an inline edit forgot the original code, so Reject could not bring it back.
- Pasting copied files on Wayland put `file://…` into the message.
- The popover of a problem stayed over the code.
- Output of a SessionStart hook in plain text did not reach the agent.

## Second version, 25 December 2026

Linux, X11 (Xvfb with a software renderer), debug build, real window with injected mouse and keyboard input, compared with
frames of the current original. **Most runs used a scripted model** behind a local `/chat/completions` server, so
they prove the window and the agent loop and say nothing about how good answers are.

**With a real model:** Claude Haiku 5.5 in a new worktree. It changed two files, followed a project rule, asked for two
approvals and ran the tests. A child session of it answered as well.

**With the scripted model, all passed at the end:**

- queue, joining a turn, Stop, `/goal`, a side chat, a child session, duplicate and copy
- adding selected text from an answer, the editor and the terminal to the message; `@terminal`; a plugin skill
- Changes: comment on a line, written commit message, commit, reject a file, mark as seen; Quick Review
- browser: pages, zoom, page sizes, find, pointing at an element, links from a conversation; clearing cookies in a
  test with a real Chrome
- terminal, and a command written from a description
- IDE view: search, file finder, inline edit, Tab completion
- wiki, codemaps, automations with "run now", plugin install, all settings pages, both themes
- all sessions: mark as done, delete dialog; message search; grouping by status; tabs; split view

**Not tried:** Codex with a real model, a finished sign-in of an ACP agent, macOS, Windows, hosted OpenAI-compatible services. `agy acp` (Antigravity) starts and asks for its sign-in, which only its owner can do.

The browser tests ran Chrome without its own sandbox, because the test container has none. Only the test script did that;
the app never turns it off.

**Bugs found on the last round, all fixed**

- "Find on page" left the focus in the message box, so the search text was sent to the agent.
- File links in the wiki did nothing.
- After a restart the model list of an older session stayed empty.
- In the IDE view the right side of a session squeezed the conversation to a strip.
- A command or commit message that ended in a backtick lost it.
- A goal was not worked on while older messages were held back.
- Inline edits and terminal commands went to the agent of the New session page and not to the one of the session.

**Bugs found by a second review by another agent, then confirmed and fixed**

- After a Quick Review with another model, a session on its default model stayed on the review model.
- Once a paused queue was emptied by hand, later messages were never sent on their own.
- The up and down keys overwrote an earlier message that had been brought back and changed.
- `/goal` lost what `@terminal` and other mentions stand for.
- A finished goal was not saved, so it came back after a restart.
- The settings offered `Fetch(…)` rules, but they were refused.

Repeating the test in the window found two more, fixed as well: a page opened from a link could stay blank, and the model
list of Quick Review was empty until the model picker had been opened once.

## First version, 24 December 2026

Linux, X11 (Xvfb with a software renderer), release build. Everything went through the real window
with injected mouse and keyboard input, against a small git repository. The numbered steps are those agreed in
[GRILLING.md](history/GRILLING.md).

The app was rebuilt many times on the way, because the test found bugs. At the end the steps were repeated on the last
two builds, which differ only in when transcript rows are saved and in the label "Stopped". Two parts were seen only on
earlier builds: allowing a command of Claude, and resuming the ACP session after a restart. `cargo test` and clippy
pass on the final code.

| # | Step | Agent used | Result |
|---|---|---|---|
| 1 | Streamed reply, one command allowed, one denied, file changed on disk | Claude, real Haiku | passed |
| 2 | Restart, reopen, still remembers | Claude | passed |
| 3 | Stop during a turn with a queued message, queue stays paused | Claude | passed |
| 4 | Approve, deny, stop, resume after restart | Qwen Code from the ACP registry, local model | passed |
| 5 | Tool loop that edits a file and runs a command | Built-in API agent, llama.cpp with Qwen3.5 4B | passed |
| 6 | Command and file approval, bypass, real quota error | Real `codex` program with a mock model server; the real login for the quota error | passed |
| 7 | Sessions in Running, Blocked and Ready at the same time | Claude and local model | passed |
| 8 | Worktree session, changes, quick review, commit | Claude | passed |
| 9 | A Deny rule stops an edit in Code mode | Claude | failed in a worktree at first, fixed, then passed |
| 10 | `kill -9` of the app | Claude, Codex, Qwen Code | passed, no process was left and the history came back |
| 11 | 5,000 items: scroll and type while streaming | Claude | passed, 170 MB, same load as a short session |

Also tried: Plan mode with approval, Smart mode, duplicating a session, changing a command before it runs, two
sessions side by side, saving in the editor, the terminal, both themes, and a Claude session with the user's own hooks
and MCP servers.

### Differences from the plan

- Step 4 named `muse` and `omp`. Both start, list their models and show their errors, but neither reached a model: one
  has a billing problem, the other uses the same key. Qwen Code took their place.
- In step 6 the first command ended with exit code 1, because the test container does not allow the sandbox Codex uses.
  In Bypass mode the command ran.

### Bugs the test found, all fixed

- Rules of a folder did not apply to its worktrees, and "always allow" was saved for the worktree only.
- With ACP agents that offer lasting permissions first, "Always allow" was the highlighted button.
- A command changed by a person was shown as the original one, and Claude was not told about the change.
- After changing a command, keyboard shortcuts stopped working until the next click.
- Codex reuses item numbers, so a new turn overwrote older replies.
- An empty command from a small model asked for approval.
- A command that was running when the app was killed was missing from the history.
- Enter started a session without a model, and the only model of a local server was not always picked.
- The worktree checkbox and Bypass mode carried over to the next session.
- The editor pushed a second session out of the window.
- Smaller things: line breaks lost in replies, errors told twice, edit approvals without the file name, refused ACP calls
  shown as failed.

### Not explained

Once, text typed right after opening the New session page was lost. Eight repeats, among them the exact same clicks, all
worked. See [issues/lost-typing.md](issues/lost-typing.md).

## Reject keeps what the person did between turns (DEB-70)

Linux, X11 (Xvfb), debug build of the three branches of 0.1.0 together, scripted model.

| Tried | Result |
|---|---|
| A turn writes a file, the person changes another file, a second turn runs a command after "Allow", then "Reject all" | The list of changes has only the two files of the agent. Both are gone, the line of the person stays |

Not tried: an agent that wakes by itself, a full disk, parts rejected at once, deleting through links, redirects of fetch, saving, the questions about settings,
the terminal app of DEB-79, a server over ssh, Claude Code, Codex and ACP, macOS.
