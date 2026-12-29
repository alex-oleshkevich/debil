---
name: code-style
description: How the code, comments, commits and interface text of debil read. Use before writing or reviewing Rust here, before naming something, and before writing any words a person sees in the window, a message or a document.
---

# Style

Match the file you are in. What follows is what all of them share.

## Code

- **Short and plain.** The smallest change that works. No option, trait or layer for a case nobody has.
- **Look here first**: `ui.rs` and `theme.rs` have buttons, blanks, colours and sizes; `store.rs` reads and writes files so that a crash loses nothing.
- **Names say what it is for the person**: `still`, `hand_back`, `is_taken_over`. A `bool` reads as a statement. Closed sets are enums.
- **Comments give the reason** that the code cannot show, in a plain sentence. `///` on a field says what it means, not what type it has.
- `anyhow` for errors. A person reads them, so they say what happened and what to do. No `unwrap` on what comes from outside.
- `// ponytail:` marks a limit that was accepted on purpose, with what is missing.
- `rustfmt` was not run on every file. Format what you wrote, and leave the rest of the file as it is.

## Words a person reads

- Simple English and whole words: "Its agents go on there." No names from the code, no exclamation marks, no praise.
- A question says what will happen and where. A failure says what is lost and what is not.
- Buttons are verbs: "Take over", "Hand back", "Run it again".

## The window

- Dense and quiet, as in Zed: neutrals and one blue, no cards, no gradients, no banners where a line in the panel does.
- Colour never says something alone; words or an icon say it too.
- Everything works with the keyboard, in light and dark, and in the narrowest panel. A row that has no room wraps, it is not cut.
- An empty panel says why it is empty and what to do.
- `docs/mockups/zed` is what was agreed on.
