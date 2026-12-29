---
name: builds
description: How to build debil on this shared computer - one build at a time through the queue, with shared dependencies, all errors collected in one turn. Use before any cargo build, check, clippy, test or run, and when a build waits, fails or slows the computer down.
---

# Builds

`cargo` on this computer is a wrapper: three builds of all projects run at once, the rest wait, often for an hour. Debil takes one of those places at
most, so that the user can keep working.

## One turn

From your worktree:

```sh
"$(git rev-parse --path-format=absolute --git-common-dir)/../target/dev/turn.sh" bash my-round.sh > turn.log 2>&1
```

`turn.sh` waits for the place and for other builds of debil, sets the libraries this computer lacks, and shares
the `target` of the main checkout. Everything your script does is one turn. Run it in the background with a `timeout` of 21600000 (six hours):
whoever is stopped while waiting starts again at the end of the queue.

- **The queue is fair, and stays so.** One waiting turn per session, none in reserve. A turn ends when its build ends: no waiting for corrections,
  no next build in the same place.
- If another build of debil runs when your turn comes, `turn.sh` gives the place away and queues again.
- The queue is the only way to a compiler: no `rustc` beside it, no place in it taken by hand, no second target folder.
- A turn builds the files as they are when it starts, so go on editing while you wait. Leave the tree whole: merge in another worktree and
  fast-forward.
- Cargo looks at the times of files, and the target folder is shared with other branches. Give yours a new time at the start of your script, or it
  may take what another branch has built: `find crates -name '*.rs' -exec touch {} +`.

## Several branches wait

Merge them into one throwaway train branch and build it once, in one turn (the global `build-train` skill, if you have it). The train branch stays on
this computer, in a worktree of its own, and builds with `turn.sh` like any other. It has no build folder of its own: `target` is shared, so never
delete it. Remove only the train branch, its worktree and your copies. Each branch then goes into `master` through its own pull request.

A pull request is also a build: CI checks it on Linux and macOS, and keeps the Linux programs for three days (`gh run download <run> -n programs`).

## Make a turn count

One turn does all of this, so nobody waits twice:

1. `cargo build --workspace --bins --tests --features debil/driver --keep-going`: all errors at once.
2. Copy what was built (`debil`, `debil-server`, the test programs named in `--message-format=json`) to a folder of your own. The next build of
   somebody else replaces them.
3. `cargo clippy --workspace --all-targets --features debil/driver -- -D warnings`.

A failure costs a whole wait. Read your changes once more before you queue, above all after a merge.

Tests run from the copies, outside of the queue. See `testing`.
