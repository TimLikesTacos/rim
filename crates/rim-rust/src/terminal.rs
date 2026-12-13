//! Terminal sessions for the bottom panel: a program on a pseudo-terminal
//! (`portable-pty`), its output fed through a VT100 emulator (`vt100`).
//! The app polls for output, writes keys, and copies the screen into the
//! editor's [`TermScreen`] for drawing.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use rim_core::{TermCell, TermColor, TermScreen, TerminalKind};

/// Lines of history kept per session.
const SCROLLBACK: usize = 5000;

pub struct Terminal {
    parser: vt100::Parser<Replies>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    output: Receiver<Vec<u8>>,
    size: (u16, u16),
    exited: bool,
}

impl Terminal {
    /// Start `kind`'s program in `cwd` on a `rows` x `cols` terminal.
    pub fn spawn(kind: TerminalKind, cwd: &Path, rows: u16, cols: u16) -> Result<Self, String> {
        let mut cmd = match kind {
            TerminalKind::Shell => CommandBuilder::new_default_prog(),
            TerminalKind::Claude => {
                if !on_path("claude") {
                    return Err(
                        "claude isn't installed (see https://claude.com/claude-code)".into(),
                    );
                }
                CommandBuilder::new("claude")
            }
        };
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let (rows, cols) = (rows.max(2), cols.max(10));
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("can't open a terminal: {e}"))?;
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("can't start {}: {e}", kind.label()))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let (tx, output) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Self {
            parser: vt100::Parser::new_with_callbacks(
                nz(rows),
                nz(cols),
                SCROLLBACK,
                Replies::default(),
            ),
            master: pair.master,
            writer,
            child,
            output,
            size: (rows, cols),
            exited: false,
        })
    }

    /// Take the program's output; whether the screen changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.output.try_recv() {
                Ok(bytes) => {
                    self.parser.process(&bytes);
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.exited = true;
                    break;
                }
            }
        }
        // Answer the terminal queries the program sent.
        let replies = std::mem::take(&mut self.parser.callbacks_mut().out);
        if !replies.is_empty() {
            let _ = self.write(&replies);
        }
        changed
    }

    /// The program has ended (its output closed, or it was reaped).
    pub fn exited(&mut self) -> bool {
        self.exited || matches!(self.child.try_wait(), Ok(Some(_)))
    }

    /// Send bytes (keys) to the program. Typing jumps back to the live screen.
    pub fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.parser.screen_mut().set_scrollback(0);
        self.writer.write_all(bytes)?;
        self.writer.flush()
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(2), cols.max(10));
        if (rows, cols) == self.size {
            return;
        }
        self.size = (rows, cols);
        self.parser.set_size(nz(rows), nz(cols));
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Scroll through history by `n` rows (positive = back in time).
    pub fn scroll(&mut self, n: isize) {
        let screen = self.parser.screen_mut();
        let to = screen.scrollback().saturating_add_signed(n);
        screen.set_scrollback(to);
    }

    /// Arrow keys send `ESC O A` instead of `ESC [ A` (vim, less...).
    pub fn application_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }

    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    /// The visible screen as plain cells.
    pub fn screen(&self) -> TermScreen {
        let s = self.parser.screen();
        let (rows, cols) = s.size();
        let (rows, cols) = (rows.get(), cols.get());
        let cells = (0..rows)
            .map(|r| {
                (0..cols)
                    .map(|c| s.cell(r, c).map(cell).unwrap_or_default())
                    .collect()
            })
            .collect();
        let scrollback = s.scrollback();
        let cursor = (!s.hide_cursor() && scrollback == 0).then(|| s.cursor_position());
        TermScreen {
            rows: cells,
            cursor,
            scrollback,
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn cell(c: &vt100::Cell) -> TermCell {
    TermCell {
        text: c.contents().to_string(),
        fg: color(c.fgcolor()),
        bg: color(c.bgcolor()),
        bold: c.bold(),
        dim: c.dim(),
        italic: c.italic(),
        underline: c.underline(),
        inverse: c.inverse(),
        continuation: c.is_wide_continuation(),
    }
}

fn color(c: vt100::Color) -> TermColor {
    match c {
        vt100::Color::Default => TermColor::Default,
        vt100::Color::Idx(i) => TermColor::Indexed(i),
        vt100::Color::Rgb(r, g, b) => TermColor::Rgb(r, g, b),
    }
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n.max(1)).unwrap_or(NonZeroU16::MIN)
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Answers to the queries programs make of their terminal (they may wait
/// for them): cursor position, device attributes, colours.
#[derive(Default)]
struct Replies {
    out: Vec<u8>,
}

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, c, first) {
            // Cursor position report.
            (None, 'n', 6) => {
                let (row, col) = screen.cursor_position();
                self.out
                    .extend(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
            }
            // Status report: OK.
            (None, 'n', 5) => self.out.extend(b"\x1b[0n"),
            // Primary device attributes: a VT220-ish terminal.
            (None, 'c', 0) => self.out.extend(b"\x1b[?62;22c"),
            // Secondary device attributes.
            (Some(b'>'), 'c', 0) => self.out.extend(b"\x1b[>1;10;0c"),
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        // Foreground / background colour queries (`ESC ] 11 ; ? BEL`):
        // answer with the editor's colours so programs pick a dark theme.
        if let [which @ (b"10" | b"11"), b"?"] = params {
            let rgb = if *which == b"10" {
                "abab/b2b2/bfbf"
            } else {
                "2828/2c2c/3434"
            };
            let which = std::str::from_utf8(which).unwrap_or("11");
            self.out
                .extend(format!("\x1b]{which};rgb:{rgb}\x1b\\").as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &Terminal) -> String {
        t.screen()
            .rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| if c.text.is_empty() { " " } else { &c.text })
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn runs_a_shell_and_shows_output() {
        let dir = std::env::temp_dir();
        let mut t = Terminal::spawn(TerminalKind::Shell, &dir, 10, 40).unwrap();
        t.write(b"echo hi-$((40+2))\r").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !text(&t).contains("hi-42") {
            assert!(
                std::time::Instant::now() < deadline,
                "no output:\n{}",
                text(&t)
            );
            t.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        t.resize(5, 30);
        assert_eq!(t.screen().rows.len(), 5);
        assert_eq!(t.screen().rows[0].len(), 30);
        t.write(b"exit\r").unwrap();
        while !t.exited() {
            assert!(std::time::Instant::now() < deadline, "shell didn't exit");
            t.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn answers_cursor_position_queries() {
        let mut parser = vt100::Parser::new_with_callbacks(nz(5), nz(20), 0, Replies::default());
        parser.process(b"ab\x1b[6n\x1b[c\x1b]11;?\x07");
        let out = String::from_utf8(parser.callbacks().out.clone()).unwrap();
        assert_eq!(out, "\x1b[1;3R\x1b[?62;22c\x1b]11;rgb:2828/2c2c/3434\x1b\\");
    }
}
