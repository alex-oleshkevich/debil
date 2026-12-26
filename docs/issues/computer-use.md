# Computer use: what is open

It works on X11, on Wayland with compositors that let programs send input (tried with Sway), and on GNOME through the portal for remote
control (tried with GNOME 48 in a container without a graphics card). GNOME asks once. In its question the switch “Allow Remote Interaction” is off at
first; without it the app says so and asks again the next time.

- **KDE** uses the same portal, but was not tried. Others report that it asks again each time.
- **One program at a time** works through the accessibility tree only. Coordinates cannot be bound to a window on Wayland, so the mouse and
  pictures are switched off in that mode.
- **The Stop button.** On X11, and on Wayland where the compositor has layers, it is a small window above the others. GNOME has no such place:
  there it is in the window of debil, and GNOME shows its own sign at the top.
- Programs that say nothing to screen readers can only be used by pictures.

Not tried: several screens and a scale other than 1 on a real desktop, macOS, Windows, a real model.
