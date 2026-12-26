# Try macOS and Windows

Only Linux was tested, with X11 and with Wayland (Sway). The code avoids Linux-only calls outside `cfg` blocks, but nothing was compiled for other systems. Process groups, the login shell's `PATH` and the terminal are the most likely trouble.
On macOS the app bundle has to say why it uses the microphone (`NSMicrophoneUsageDescription`), or voice input gets no sound.
