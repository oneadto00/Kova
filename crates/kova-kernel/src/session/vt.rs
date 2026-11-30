use alacritty_terminal::event::{Event as AlacrittyEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use kova_protocol::session::PtyGridSnapshot;

/// Default scrollback history ceiling (10,000 lines, capped at ~16 MiB on snapshot serialization).
pub const DEFAULT_SCROLLBACK_LINES: usize = 10_000;
const MAX_SCROLLBACK_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

/// Pluggable VT state machine abstraction owned exclusively by `kovad`.
pub trait VtEngine: Send {
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: u16, rows: u16);
    fn snapshot(&self, session_id: &str, seq: u64) -> PtyGridSnapshot;
}

#[derive(Clone, Copy)]
struct SimpleSize {
    cols: usize,
    rows: usize,
}

impl Dimensions for SimpleSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone, Default)]
struct NoopEventListener;

impl EventListener for NoopEventListener {
    fn send_event(&self, _event: AlacrittyEvent) {}
}

/// Authoritative VT100/xterm-256color/truecolor terminal state machine powered by `alacritty_terminal`.
pub struct AlacrittyVtEngine {
    term: Term<NoopEventListener>,
    processor: Processor,
    cols: u16,
    rows: u16,
}

impl AlacrittyVtEngine {
    pub fn new(cols: u16, rows: u16) -> Self {
        let safe_cols = cols.max(2);
        let safe_rows = rows.max(1);
        let config = TermConfig {
            scrolling_history: DEFAULT_SCROLLBACK_LINES,
            ..TermConfig::default()
        };
        let size = SimpleSize {
            cols: safe_cols as usize,
            rows: safe_rows as usize,
        };
        let term = Term::new(config, &size, NoopEventListener);
        Self {
            term,
            processor: Processor::new(),
            cols: safe_cols,
            rows: safe_rows,
        }
    }

    fn read_line_text(&self, line_idx: i32) -> String {
        let grid = self.term.grid();
        let cols = grid.columns();
        let mut s = String::with_capacity(cols);
        for c in 0..cols {
            let cell = &grid[Point::new(Line(line_idx), Column(c))];
            s.push(cell.c);
        }
        s.trim_end().to_string()
    }
}

impl VtEngine for AlacrittyVtEngine {
    fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        let safe_cols = cols.max(2);
        let safe_rows = rows.max(1);
        self.cols = safe_cols;
        self.rows = safe_rows;
        let size = SimpleSize {
            cols: safe_cols as usize,
            rows: safe_rows as usize,
        };
        self.term.resize(size);
    }

    fn snapshot(&self, session_id: &str, seq: u64) -> PtyGridSnapshot {
        let grid = self.term.grid();
        let screen_lines = grid.screen_lines();
        let history_size = grid.history_size();
        let cursor = grid.cursor.point;
        let alt_screen = self.term.mode().contains(TermMode::ALT_SCREEN);

        // Extract visible screen grid rows (0..screen_lines).
        let mut lines = Vec::with_capacity(screen_lines);
        for row in 0..screen_lines {
            lines.push(self.read_line_text(row as i32));
        }

        // Extract scrollback lines (oldest to newest: -history_size .. 0), bounded by 16 MiB.
        let mut scrollback_lines = Vec::new();
        let mut used_bytes = 0usize;
        if history_size > 0 {
            let mut rev_collected = Vec::new();
            for offset in 1..=history_size {
                let text = self.read_line_text(-(offset as i32));
                if used_bytes + text.len() > MAX_SCROLLBACK_SNAPSHOT_BYTES {
                    break;
                }
                used_bytes += text.len() + 1;
                rev_collected.push(text);
            }
            rev_collected.reverse();
            scrollback_lines = rev_collected;
        }

        PtyGridSnapshot {
            session_id: session_id.to_string(),
            seq,
            cols: self.cols,
            rows: self.rows,
            cursor_x: cursor.column.0 as u16,
            cursor_y: cursor.line.0.max(0) as u16,
            alt_screen,
            lines,
            scrollback_lines,
        }
    }
}
