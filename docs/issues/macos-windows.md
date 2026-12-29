# Try macOS and Windows

Only Linux was tried by hand, with X11 and with Wayland (Sway). GitHub builds the app for macOS on Apple silicon and runs the tests there. Nobody
has opened the window yet. Nothing was compiled for Windows.

What is known about macOS:

- **Not there:** the icon in the system tray, the sandbox, reading the windows of other programs by name, and Escape as a way to stop an agent
  that uses the computer.
- **Terminal apps:** a program is known by the name that `ps` shows. One that gives itself another name, or that is in a folder with a space in
  its name, is not recognised as a shell. On Linux `/proc` tells its real name.
- **Links:** `/etc`, `/tmp` and `/var` are links there. A rule that allows `Read(/etc/*)` matches nothing, so the app asks. A rule that denies
  `Read(/etc/**)` does not cover the same files under `/private/etc`. The same is true on Linux for every folder that is a link.
- **Microphone:** without an app bundle that says why it is used (`NSMicrophoneUsageDescription`), voice input may get no sound.
- **Servers:** the tests with another computer run on Linux only, as the program for it is only built for Linux.
