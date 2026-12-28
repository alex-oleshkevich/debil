# What the tabs for terminal programs and phones leave out

**Terminal programs** have their tab now: `crates/core/src/tui` and `crates/app/src/tui_view.rs`. Left out: folders on other computers,
more than one program for a session, and what a program puts into the clipboard.

**Phones.** The Android emulator has its tab, too: `crates/core/src/android` and `crates/app/src/android_view.rs`. Left out: real phones,
building for Gradle, Flutter and React Native, and the simulator of iOS, which exists on macOS only.
See [the research](mobile-research.md).
