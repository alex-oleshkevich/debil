---
name: work-in-team
description: Hand work on debil to other agents and take it back - what a brief says here, who builds, who reviews. Use when more than one task is in flight, or before a subagent or another session writes or reviews code.
---

# Work in a team

The session that gives the work owns the result: it reads the diff, decides on each finding, does the live run and opens the pull request.

## The brief

`spec-precision` shapes it. A worker has none of your context, so the brief for this project also says:

- its worktree and branch; other worktrees and the main checkout are read only;
- the skills to load: `karpathy-guidelines`, `code-style`, and `testing` if it tests;
- who builds: workers edit and commit, and your session takes one turn for all of them (`builds`);
- tests and live runs use folders of their own, never the settings, sessions, keyring or logins of the user;
- the repository is public: no names of people, computers or other projects;
- if the brief contradicts the code, stop and say so.

## Review

`adversarial-review` shapes the brief. The reviewer gets the pull request or a commit and changes nothing.

## Where the general skills differ

Where `planning` or `epic-orchestrator` say otherwise, this file and `AGENTS.md` win: workers commit on their branch, and work reaches `master`
through a pull request, never through a local merge.
