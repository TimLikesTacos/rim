# rim dev todos

Queued from inside rim with `:todo <text>`. Claude: these are tasks from the
user. Work through unchecked items and tick them (`- [x]`) when done.

- [x] open / close the directory tree. include mouse interactions _(2026-12-13 01:03 UTC)_
- [x] i would like to be able to create horizontal and vertical splits. if ctrl h and ctrl v are available let s use them or discuss options. I would also like to use ctrol arrow to select which one is active. _(2026-12-13 01:05 UTC)_
- [x] i like havingthe space in normal mode be the leader key. I also way ability to rename a variable using the lsp _(2026-12-13 01:05 UTC)_
- [x] I like using the k key in normal mode to show the function definitiiona and docs in a pop up _(2026-12-13 01:06 UTC)_
- [x] resize windows using leader r to enable then arrows to widen / shrink _(2026-12-13 01:25 UTC)_
- [x] replace with r in normal should work. _(2026-12-13 01:27 UTC)_
- [x] there is cursor flickering occuring when saving and cargo clippy and check are running. This is annoying and shouldn't happen. the cursor appears on the status tree _(2026-12-13 01:27 UTC)_
- [x] git branch should show in the status bar _(2026-12-13 01:28 UTC)_
- [x] i would like a way to quickly cycle to the next test failure or compiler error _(2026-12-13 01:28 UTC)_
- [x] support yaml lsp _(2026-12-13 01:29 UTC)_
- [x] support searching in file with `:/` _(2026-12-13 02:10 UTC)_
- [x] support sed statements in : _(2026-12-13 02:10 UTC)_
- [x] i want to be able to tag a line in normal mode, that allows me to a comment. THese comments can be notes to a future self, todo items for you, or comments for a MR _(2026-12-13 22:18 UTC, in src/app.rs)_
- [x] I want to be able to go "back". I'm not a big fan of opening new buffers because I never manage them. My workflow is say I'm on foo.rs, and it has a struct where I `gd` to the definition that is in another file, I want to save my spot, go to the file, and maybe move around looking at the code, but go back to where I was _(2026-12-13 22:20 UTC, in crates/rim-term/src/hit.rs)_
- [x] there is a visual bug around line 363 of app.rs (maybe otehrs) where the text has the 'disabled' affect, a littl greyer than normal. Some didgits in the line numbering also have this. scrolling down a bit clears it, but scrolling back up reinstates this bug _(2026-12-13 22:22 UTC, in src/app.rs)_
- [x] the command cheat sheet is also not visible when the cursor is in the greyed out area of the visual bug. I would like a helper menu pop up when I type the first letter of a command that has more (for example z) and I can't remember what to do next, it give me the options (so M for collapse, R for expand, = for spelling) _(2026-12-13 22:28 UTC, in crates/rim-core/src/layout.rs)_
- [x] matching parans , brackets should be highlighted when the cursor is on one. _(2026-12-17 13:50 UTC)_
- [x] pasting from the clipboard is awfule _(2026-12-17 13:50 UTC)_
- [x] autogenerate brackets and parans. like when I make `fn something () {` it should auto create (spaced correctly) the closing bracket _(2026-12-17 13:51 UTC)_
