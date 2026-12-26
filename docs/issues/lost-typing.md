# Text typed on the New session page was lost once

Seen once in the live test: a 5,000-item session was streaming, the New session page was opened, the message box clicked
and a message typed within about a second. The box stayed empty and nothing was sent anywhere. Eight repeats worked.

Things to look at: focus moved by a deferred `refocus` in `session_view.rs`, or input dropped by the X server while the
software renderer was busy.

A likely cause is gone: the box was emptied when a session that was being created became ready, with whatever had been typed
in the meantime. Now it is emptied when the message is sent. Not proven, so this stays open until it is not seen again.
