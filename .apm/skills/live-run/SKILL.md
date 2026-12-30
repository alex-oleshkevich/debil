---
name: live-run
description: Running the real debil window on a hidden display with a scripted model, driving it with mouse and keyboard, and taking screenshots, also with a server over ssh. Use to see a change work, to reproduce what a person reports, and before a merge into master.
---

# Live run

The app runs on a display of its own, with settings of its own and a scripted model, never on the desktop or with the logins of the user.

The programs are beside this file. `DIR` is an empty folder in your scratchpad, `APP` a copy of `debil` built with `--features debil/driver`.

```sh
sh up.sh DIR APP [FOLDER]          # hidden display, model, window
python3 drive.py DIR 'click 700 217' 'type edit word' 'key enter'
python3 drive.py DIR 'shot sent'
sh down.sh DIR
```

- Coordinates are those of the screenshot, 1440 by 900. `find role:button` lists what is there. Screenshots are in `DIR/shots`: open every one.
- The model does what the message says: `slow 20` writes for 20 seconds, `edit word` writes `word.txt`, `run it` runs a command, and
  `tool browser {"action":"open","url":"http://localhost:8000"} then {"action":"read"} end` calls a tool step by step.
- Pick free numbers for `SHOWN` (display) and `MODEL` (port) when another session has a live run: `SHOWN=95 MODEL=18300 sh up.sh ...`.
- No keyring can be reached there. Never type a real key.

## With a server

Make a container with `sshd`, put a host into `DIR/home/.ssh/config`, copy `debil-server` as `debil-server-x86_64` into a folder, name that folder in
`DEBIL_SERVER_DIR`, and give `box:/home/dev/project` as the `FOLDER`. To lose the connection, end the `sshd` of the connection and let the next ones
fail. Keep it away for some seconds: the interesting part is what happened there meanwhile.

## With a real Android

There is no `/dev/kvm` where the agents run, but the computer has it. Run debil itself in a container that gets it, so that debil starts the emulator:

- `docker run --device /dev/kvm`, an image with X, Vulkan and Xvfb, `ANDROID_HOME` on the SDK, mounted read only. Docker needs the paths of the
  computer, which differ from those here: `docker inspect "$(hostname)"` lists them under `Mounts`.
- A virtual device of your own in `~/.android/avd` of the container. The system image is in the SDK. Never take the device of another session.
- The emulator hangs at the start without an IPv6 address: `--cap-add NET_ADMIN --sysctl net.ipv6.conf.default.disable_ipv6=0`, then a `dummy`
  interface with any address of `fd00::/8`.
- Try `hw.keyboard = no` and `yes`: keys take different ways. When the computer is busy, Android needs ten minutes to start and closes slow apps.

## What to try

The way it is meant, then: cancelled in the middle, refused, the program killed, the app started again, no connection, two windows, a long name, the
narrowest panel, light and dark.

## Afterwards

End what you started, by the numbers in `DIR`. Remove your containers. Write a table with what worked, how you tried to break it and **what was not
tried** into `docs/LIVE-TEST.md`.
