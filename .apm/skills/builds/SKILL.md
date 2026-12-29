---
name: builds
description: How to build debil on this shared computer - one build at a time through the queue, with shared dependencies, errors collected in one turn. Use before any cargo build, check, clippy, test or run, and when a build waits, fails or slows the computer down.
---

# Builds

`cargo` on this computer is a wrapper: three builds of all projects run at once, the rest wait, often for an hour. Debil takes one of those places at
most, so that the user can keep working.

## One turn

From your worktree:

```sh
/home/alex/.t3/projects/debil/target/dev/turn.sh bash my-round.sh > turn.log 2>&1
```

`turn.sh` waits for the place and for other builds of debil, sets the libraries this computer lacks, and shares
`/home/alex/.t3/projects/debil/target`. Everything your script does is one turn. Run it in the background with the longest timeout there is.

- One waiting turn per session. More of them take the places of other projects.
- The queue is the only way to a compiler: no `rustc` beside it, no `XPS_CARGO_SLOT` by hand, no second target folder.
- A turn builds the files as they are when it starts, so go on editing while you wait. Leave the tree whole: merge in another worktree and
  fast-forward.
- Cargo looks at the times of files, and the target folder is shared with other branches. Give yours a new time at the start of your script, or it
  may take what another branch has built: `find crates -name '*.rs' -exec touch {} +`.

## Make a turn count

One turn does all of this, so nobody waits twice:

1. `cargo build --workspace --bins --tests --features debil/driver --keep-going`: all errors at once.
2. Copy what was built (`debil`, `debil-server`, the test programs named in `--message-format=json`) to a folder of your own. The next build of
   somebody else replaces them.
3. `cargo clippy --workspace --all-targets --features debil/driver -- -D warnings`.
4. After a failure wait up to four minutes for a correction, then build again in the same turn. 40 minutes at most, then let go.

Tests run from the copies, outside of the queue. See `testing`.
