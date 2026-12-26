# Computer use on GNOME and KDE, and without pictures

Computer use works on X11, and on Wayland with compositors that let programs send input (tried with Sway).

**GNOME and KDE on Wayland** do not allow that. They want the RemoteDesktop portal, which shows a question of the desktop itself.
`enigo` has a branch for it, but in version 0.6.1 it panics when there is no D-Bus, so it is switched off. The way there: ask
through `ashpd`, keep the token, and send input with the portal's own calls. Until then the agent gets an error that says so.

**The accessibility tree.** The original reads names and places of buttons first and takes a picture only when that is not enough. Here there are
only pictures, which cost more and miss small targets. On Linux that would be AT-SPI through the `atspi` crate.

**One program at a time.** The original can be allowed to use a single program. Here it is the whole screen, except debil's own window and
the dialogs that ask for a password.

Not tried: several screens, a scale other than 1, macOS, Windows, a real model.
