# Product research (24 and 25 December 2026)

The first version here followed older pictures of the product: a board with three columns and an Agent/Editor switch. It
was redesigned on 23 October 2026 (version 3.11.212 in its changelog), so the window was
built again after frames of the current version. A review by Gemini Neon pointed this out.

## Compared with the current version

| Part of the original | Here |
|---|---|
| Agent Command Center: sessions, folders, child sessions, add to chat, duplicate, queue, notifications | yes |
| Modes and permissions | yes, in every mode but with ACP agents only as far as they ask |
| Fusion and Adaptive | Claude and API agents, not Codex and ACP |
| Browser with element picking | yes, also as a tool for all agents |
| Changes, line comments, commit, Quick Review | yes |
| Worktrees with setup hooks | yes |
| Terminal: command from a description, selection and `@terminal` in chat | yes |
| Tab completion, inline edits, codemaps, wiki | yes; wiki and codemaps are made by your own agent |
| Rules, skills, hooks, subagents, plugins, MCP servers | yes, own files and those of Claude Code are read |
| ACP agents and their registry | yes, sign-in tried up to the question |
| Cloud agents, handoff, sharing, team administration | no, they need a service. [Remote servers](REMOTE.md) over ssh and containers work |
| Computer use | yes, not on GNOME or KDE with Wayland |
| Voice input | yes, recognized on this computer |
| Sandbox | on Linux, for the API agent. Claude and Codex have their own |
| Arena | yes, up to picking a result; no ranking across people |
| Language servers | those that are installed; no debugger, no extensions |
| Pull requests | GitHub, through `gh` |

What is still missing is in [issues/left-out-of-the-clone.md](issues/left-out-of-the-clone.md).

The rest of this page is the research for the first version.

The product is a VS Code-based IDE whose default surface is an
"Agent Command Center" for local, cloud and third-party (ACP) agents.

## What the product does
| Area | Behaviour | Source |
|---|---|---|
| Shell | `Agent` / `Editor` switch in the title bar; sidebar with New session, Sessions, Spaces | screenshots, video |
| Sessions board | Board / List; columns Running, Blocked, Ready; filters Status, Space, PR, Agent, Time, Archived; search | screenshots |
| Cards | title, space, agent icon, state or age, unread dot, PR state | screenshots |
| Spaces | groups of related sessions in the sidebar | screenshots |
| Session | streaming transcript, collapsed "Thoughts", tool and command cards, composer with mode + model + agent selectors | video, docs |
| Modes | Code, Smart, Ask, Plan, Bypass Permissions | modes.md |
| Permissions | Deny > Ask > Allow; `Read()`, `Write()`, `Exec()`; approve once / session / always; edit command before approval | permissions.md |
| Queue | messages sent while the agent works are queued and editable | agent-command-center.md |
| Duplicate | branch a conversation | agent-command-center.md |
| Worktrees | chosen at session start; never auto-merged; not deleted with the session | worktrees.md |
| ACP | registry.json (`agents[].distribution.binary.<platform>.{cmd,args}`), env per agent, reload; no download | acp.md |
| Custom ACP | initialize, session/new, prompt, cancel, update, request_permission; config option `mode`; fs + form elicitation; no terminal capability | acp-custom.md |
| Quick Review | sends unified diff to a review model from the session | quick-review.md |
| Rules / skills | `AGENTS.md`, `.debil/rules`, `SKILL.md` | customizations.md |
| Notifications | OS notification on finish / needs input, off by default | agent-command-center.md |
| Also | in-app browser, cloud VMs, handoff, Tab completion, Fusion, integrations, computer use | desktop page |

## Feedback
Evidence is thin: most reviews are documentation analysis; about eight relevant HN comments. The Trustpilot
score (1.4/5, 58 reviews) is second-hand and unverified.

**Pros**: ACP lets people run Claude Code, Codex and OpenCode in one UI; a board for many parallel agents;
full IDE retained; smooth migration; quick releases.

**Cons and what we do about them**
| Complaint | Response here |
|---|---|
| Opaque quotas / billing | bring your own keys and logins; show tokens and cost per session |
| Cloud and desktop use different harnesses | one event model for every provider |
| Agent-first default slows editor-first people | remember the last surface |
| Spaces undercooked | a space carries a directory and default agent |
| Mixing harnesses is awkward | same modes, approvals and transcript everywhere |
| Data used for training by default | no backend, no telemetry, all state on disk |
| Vendor removal of Cascade at short notice | providers are pluggable |
