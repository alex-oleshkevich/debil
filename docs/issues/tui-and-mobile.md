# Views for terminal programs and phones

Both would work like the browser tab: one view that the person and the agent share.

**Terminal programs, first.** The terminal of the app already keeps a grid of cells; agents cannot reach it.

- A tool for agents: start a program, read the screen as text with colours, press keys, click, wait for a text, change the size, stop.
- The same questions and rules as for commands, and the same sandbox.
- Selected cells go into the message. Sizes such as 80×24 to pick from, both palettes, a diff of two screens.

**Phones.** Android through `adb`; the simulator of iOS exists on macOS only.

- Emulators and phones in a list, the live screen in a tab, logcat beside it.
- A tool for agents: press by the name of an element, type, read crashes, change theme, language, rotation and font size.
- An element that was pointed at goes into the message.
- Build, install and start for Gradle, Flutter and React Native.
- `android-emulator-mcp` of the same author can be the beginning.
