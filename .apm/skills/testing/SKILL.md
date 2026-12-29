---
name: testing
description: Where a test for debil belongs, how to run each suite from built programs without the build queue, and what makes them fail for no fault of the code. Use when writing or running tests, when a test fails or hangs, and before saying that something works.
---

# Testing

| What changed | Where the test goes |
|---|---|
| a rule, a parser, a file format | `mod tests` in the same file |
| a protocol of an agent, permissions, tools | `crates/core/tests/providers.rs`, against stand-ins for the agents |
| sessions, tools of a session, a connection that is lost | `crates/core/tests/server.rs`: the same test inside the app, over lines, and on a server |
| files, git, ports of another computer | `crates/core/tests/host.rs`, with a stand-in for `ssh` |
| the emulator | `crates/core/tests/android.rs`, with a stand-in for `adb` |
| a panel | `#[gpui::test]` in its file in `crates/app` |
| how it looks and feels | the `live-run` skill |

A test for a bug fails without the fix. Its name says what is true for the person: `a_server_that_was_killed_starts_again`.

## Run

From copies made by a build (see `builds`), with the libraries of `turn.sh`:

```sh
. "$(sed -n 's/^\. //p' "$(git rev-parse --path-format=absolute --git-common-dir)/../target/dev/turn.sh")"
cd crates/core && export CARGO_MANIFEST_DIR=$PWD    # crates/app for debil-*
$COPIES/server-* agents_go_on                       # one word as a filter
DEBIL_LINES=1 $COPIES/server-*                      # everything as JSON, as over ssh
```

`server`, `providers`, `host` and `android` are programs of their own, without the options of the test harness.

Everything before a merge: `debil-*`, `debil_core-*`, `host`, `providers`, `android`, `server`, and `server` with `DEBIL_LINES=1`.

## False alarms

- **`no answer` in many tests of `server` at once** means that the computer is overloaded. Look at `/proc/loadavg`, run that suite alone, and only
  then look for a bug. `server` and `debil_core` side by side are too much.
- `server` starts the `debil-server` in the shared `target/debug`. If somebody has built since, it is not yours: compare it with your copy.
- A test that waits, waits for a state that is told, never for a time.
