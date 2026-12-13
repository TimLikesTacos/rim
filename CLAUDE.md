# rim

A small, opinionated, terminal code editor for **Rust** (and the files Rust
projects live with: Cargo.toml, CI YAML, Markdown...). Modal like vim
(normal/insert/visual, `:w`, `:q`, `dd`, `gg`...) but without vimscript,
plugin managers, or a config language. Config is one small TOML file
(`rim.toml` in the project, else `~/.config/rim/config.toml`) and every key
has a sane default.

## Principles
- Opinionated over configurable. Don't add an option when a good default will do.
- Rust-focused. Rust is a scope, not a hard rule: support for files Rust devs
  routinely touch (YAML, TOML, Markdown) is in scope; general-purpose language
  support is not. Hardcode per file type rather than building a language
  abstraction.
- Common-sense names for `:` commands (`:check`, `:clippy`), never `vim_foo::bar`.
- Errors are loud: a bad config key or unknown command is an error message, never silently ignored.

## Layout (cargo workspace)
| Crate | Owns |
|---|---|
| `crates/rim-core` | Buffer (ropey), cursor/motions, `Editor` state, `Action`, undo, folds (`fold.rs`, kept on the `Buffer`), config, shared types (`Diagnostic`, `HighlightSpan`, `Misspelling`, `TermScreen`). No terminal, no subprocesses. |
| `crates/rim-term` | Rendering with ratatui. Reads `&Editor`, never mutates it. |
| `crates/rim-rust` | tree-sitter highlighting, spell checking prose (`spell.rs`, bundled en_US dictionary in `dict/`), `cargo check` / `clippy` / `test` results, LSP client: rust-analyzer (hover, rename) and yaml-language-server (hover, diagnostics), rustfmt, terminal panel sessions (`terminal.rs`: PTY + vt100). |
| `src/` (bin `rim`) | Keymap (`keymap.rs`), `:` commands (`commands.rs`), event loop (`app.rs`). Glue only. |

Data flow: key → `keymap` → `Action` → `Editor::apply`. Background checks send
`CheckResult` over a channel → `app` stores them in `editor.diagnostics`.
Highlights are recomputed when `Buffer::version()` changes.

## Conventions
- Positions are zero-based `(line, col)` where **col counts chars**, not bytes or screen cells.
- Toolchain: latest stable Rust (1.100 as of 2026-12). No MSRV to support, so keep dependencies current; edition 2024 features like let-chains are fine.
- Keep `cargo clippy --workspace --all-targets` warning-free and `cargo test --workspace` green.
- Shared types in `rim-core` are contracts: prefer additive changes (new fields/variants) over renames.
- Adding or changing a key or `:` command? Update the cheat sheet in `src/help.rs`
  (`Space ?` / `:keys`); it's kept by hand next to the keymap.

## Dev workflow
- **`TODO.md` is the user's task queue.** They add items from inside rim with
  `:todo <text>` while dogfooding (the path is baked in at compile time, so it
  always lands here whatever project rim is editing). Each entry notes the file
  being edited relative to *its* project's git root (`[todo] context` in the
  machine's config: `relative` default, `full`, `none`), so the path is a hint,
  not a location in this repo. At the start of a session,
  or when asked to "work the todos", read it, do the unchecked items, and tick
  them (`- [x]`) when done.
- `rim` on PATH is a symlink to `target/release/rim` (`scripts/install.sh`).
  `.githooks/post-commit` and `post-merge` rebuild release in the background
  (log: `target/release-build.log`).
