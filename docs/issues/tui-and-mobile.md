# Views for terminal programs and phones

Both would work like the browser tab: one view that the person and the agent share.

**Terminal programs** have their tab now: `crates/core/src/tui` and `crates/app/src/tui_view.rs`. Left out: folders on other computers,
more than one program for a session, and what a program puts into the clipboard.

**Phones.** Android through `adb`; the simulator of iOS exists on macOS only.

- Emulators and phones in a list, the live screen in a tab, logcat beside it.
- A tool for agents: press by the name of an element, type, read crashes, change theme, language, rotation and font size.
- An element that was pointed at goes into the message.
- Build, install and start for Gradle, Flutter and React Native.
- `android-emulator-mcp` of the same author can be the beginning.
