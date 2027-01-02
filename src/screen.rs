//! Windows (S 8), output streams (S 7) and the header (S 11).
use crate::{
    Config, FaultKind, Machine,
    events::Events,
    machine::{Step, Table},
    snapshot::Upper,
    text::Text,
};
use std::{mem::take, ptr};

/// The depth to which output stream 3 nests (S 7.1.2.1.1).
const TABLES: usize = 16;

/// The numbers of window properties (S 8.8.3.2).
pub(crate) mod property {
    pub const Y: usize = 0;
    pub const X: usize = 1;
    pub const HEIGHT: usize = 2;
    pub const WIDTH: usize = 3;
    pub const ROW: usize = 4;
    pub const COLUMN: usize = 5;
    pub const LEFT: usize = 6;
    pub const RIGHT: usize = 7;
    pub const ROUTINE: usize = 8;
    pub const COUNTDOWN: usize = 9;
    pub const STYLE: usize = 10;
    pub const COLOURS: usize = 11;
    pub const FONT: usize = 12;
    pub const FONT_SIZE: usize = 13;
    pub const ATTRIBUTES: usize = 14;
    pub const FOREGROUND: usize = 16;
    pub const BACKGROUND: usize = 17;
    pub const COUNT: usize = 18;
}
use property::*;

/// Black and white in the numbers of S 8.3.1 and as true colours.
const COLOURS_OF_TEXT: (u8, u8) = (2, 9);
const TRUE_COLOURS_OF_TEXT: (u16, u16) = (0, 0x7fff);

/// The window attribute that copies text to the transcript.
const TRANSCRIPT: u16 = 1 << 2;

/// All versions keep their windows as version 6 does. A character is one unit wide and high.
#[derive(serde::Serialize, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Screen {
    /// Whether output stream 1 is on.
    pub on: bool,
    pub window: usize,
    pub windows: [[u16; COUNT]; 8],
}

impl Screen {
    pub fn new(config: &Config) -> Screen {
        let mut window = [0; COUNT];
        for (property, value) in [
            (Y, 1),
            (X, 1),
            (ROW, 1),
            (COLUMN, 1),
            (COLOURS, u16::from_be_bytes(COLOURS_OF_TEXT.into())),
            (FONT, 1),
            (FONT_SIZE, 0x0101),
            (ATTRIBUTES, 0b1000),
            (BACKGROUND, TRUE_COLOURS_OF_TEXT.0),
            (FOREGROUND, TRUE_COLOURS_OF_TEXT.1),
        ] {
            window[property] = value;
        }
        let mut windows = [window; 8];
        windows[0][HEIGHT] = config.rows.into();
        windows[0][WIDTH] = config.columns.into();
        windows[0][ATTRIBUTES] = 0b1111;
        windows[1][WIDTH] = config.columns.into();
        Screen {
            on: true,
            window: 0,
            windows,
        }
    }

    /// The window with a number, of which -3 is the current one.
    pub fn find(&mut self, number: u16) -> Option<&mut [u16; COUNT]> {
        let number = match number as i16 {
            -3 => self.window,
            _ => number.into(),
        };
        self.windows.get_mut(number)
    }

    fn home(&mut self, number: usize) {
        (self.windows[number][ROW], self.windows[number][COLUMN]) = (1, 1);
    }
}

/// Move the cursor of a window to its start if it is outside.
pub(crate) fn keep_cursor(window: &mut [u16; COUNT]) {
    if window[ROW] > window[HEIGHT] || window[COLUMN] > window[WIDTH] {
        (window[ROW], window[COLUMN]) = (1, 1);
    }
}

const BLANK: u16 = b' ' as u16;

/// The cells of the upper window in versions other than 6.
pub(crate) struct Cells {
    cells: Vec<u16>,
    columns: usize,
    /// What the cells were at the last snapshot or restore.
    saved: Upper,
    changed: bool,
}

impl Cells {
    pub fn new(config: &Config) -> Cells {
        let columns = config.columns.into();
        Cells {
            cells: vec![BLANK; columns * usize::from(config.rows)],
            columns,
            saved: Upper {
                cells: None,
                columns,
            },
            changed: false,
        }
    }

    fn put(&mut self, row: u16, column: u16, c: char) {
        let (row, column) = (usize::from(row) - 1, usize::from(column) - 1);
        if column < self.columns
            && let Some(cell) = self.cells.get_mut(row * self.columns + column)
        {
            let mut code = [0; 2];
            c.encode_utf16(&mut code);
            *cell = code[0];
            self.changed = true;
        }
    }

    /// Blank from a cell, which can be the end, to the end of its row or of all.
    fn blank(&mut self, row: usize, column: usize, all: bool) {
        let from = (row * self.columns + column.min(self.columns)).min(self.cells.len());
        let row = self.columns - column.min(self.columns);
        let to = if all { self.cells.len() } else { from + row };
        self.cells[from..to].fill(BLANK);
        self.changed = true;
    }

    pub fn rows(&self, count: usize) -> Vec<String> {
        let rows = self.cells.chunks(self.columns.max(1)).take(count);
        let text = |row: &[u16]| {
            let blank = row.iter().rev().take_while(|&&c| c == BLANK).count();
            String::from_utf16_lossy(&row[..row.len() - blank])
        };
        rows.map(text).collect()
    }

    pub fn save(&mut self, rows: usize) -> Upper {
        let cells = &self.cells[..rows * self.columns];
        if take(&mut self.changed) && *self.saved.cells() != *cells {
            self.saved.cells = (!cells.is_empty()).then(|| cells.into());
        }
        self.saved.clone()
    }

    pub fn load(&mut self, from: &Upper) {
        if !take(&mut self.changed) && ptr::eq(self.saved.cells(), from.cells()) {
            return;
        }
        self.cells.fill(BLANK);
        let old = from.cells().chunks(from.columns.max(1));
        for (new, old) in self.cells.chunks_mut(self.columns.max(1)).zip(old) {
            let size = new.len().min(old.len());
            new[..size].copy_from_slice(&old[..size]);
        }
        self.changed = self.columns != from.columns;
        self.saved.cells.clone_from(&from.cells);
    }
}

impl Machine {
    /// The rows of the upper window.
    pub(crate) fn rows(&self) -> usize {
        match self.layout.version {
            6 => 0,
            _ => usize::from(self.state.screen.windows[1][HEIGHT]).min(self.config.rows.into()),
        }
    }

    pub(crate) fn texts(&self) -> Text<'_> {
        Text {
            memory: self.view(),
            layout: &self.layout,
        }
    }

    /// Set what the header says of the interpreter. The game's requests in Flags 2 stay when they
    /// are granted.
    pub(crate) fn set_header(&mut self) {
        let config = &self.config;
        let (rows, columns) = (config.rows, config.columns);
        let version = self.layout.version;
        let mut set = |at: usize, value: u8| {
            if at < self.dynamic {
                self.core.memory[at] = value;
                self.core.changed[at / crate::snapshot::PAGE] = true;
            }
        };
        set(0x32, 1);
        set(0x33, 1);
        let flags = self.program.story().bytes()[1];
        if version <= 3 {
            // A status line and an upper window, and a font of fixed pitch.
            return set(1, flags & !0x50 | 0x20);
        }
        // Bold, italic, fixed pitch and timed input.
        set(1, flags & 0x40 | 0x9c);
        set(0x1e, config.interpreter);
        set(0x1f, config.interpreter_version);
        set(0x20, rows);
        set(0x21, columns);
        if version == 4 {
            return;
        }
        let story = self.program.story().bytes();
        let sizes = [0, columns, 0, rows, 1, 1];
        for (at, value) in (0x22..).zip(sizes) {
            set(at, value);
        }
        set(0x2c, COLOURS_OF_TEXT.0);
        set(0x2d, COLOURS_OF_TEXT.1);
        // Of the requests only undo is granted.
        set(0x10, story[0x10] & if version == 6 { !1 } else { !0 });
        set(0x11, story[0x11] & !0xe8);
        let extension = usize::from(u16::from_be_bytes([story[0x36], story[0x37]]));
        let words = match extension {
            0 => 0,
            at => self
                .program
                .story()
                .memory()
                .word(at as u32)
                .map_or(0, usize::from),
        };
        let (background, foreground) = TRUE_COLOURS_OF_TEXT;
        for (word, value) in [(4, 0), (5, foreground), (6, background)] {
            if word <= words {
                for (at, byte) in (extension + 2 * word..).zip(value.to_be_bytes()) {
                    set(at, byte);
                }
            }
        }
    }

    /// Whether printed text has an effect.
    pub(crate) fn listens(&self) -> bool {
        let screen = &self.state.screen;
        let shown = match screen.window {
            0 => self.config.text,
            // Text moves the cursor there, which the story can read.
            _ => true,
        } || self.counts_lines();
        !self.state.tables.is_empty() || screen.on && shown || self.copies()
    }

    /// Whether a new line in the current window can call a routine (S 8.8.3.2.2).
    fn counts_lines(&self) -> bool {
        let screen = &self.state.screen;
        self.layout.version == 6 && screen.windows[screen.window][COUNTDOWN] != 0
    }

    /// Count the lines of a text. Holds what follows the one that calls a routine, and returns what
    /// precedes.
    fn count_lines<'a>(&mut self, text: &'a str) -> &'a str {
        let screen = &mut self.state.screen;
        let window = &mut screen.windows[screen.window];
        let lines = text.matches('\n').count();
        let left = usize::from(window[COUNTDOWN]);
        if lines < left {
            window[COUNTDOWN] -= lines as u16;
            return text;
        }
        window[COUNTDOWN] = 0;
        let last = text.match_indices('\n').nth(left - 1);
        let (now, later) = text.split_at(last.map_or(text.len(), |(at, _)| at + 1));
        if window[ROUTINE] == 0 {
            return text;
        }
        self.held = Some((window[ROUTINE], later.into()));
        now
    }

    /// Whether text goes to the transcript.
    fn copies(&self) -> bool {
        let screen = &self.state.screen;
        let window = match self.layout.version {
            6 => screen.windows[screen.window][ATTRIBUTES] & TRANSCRIPT != 0,
            _ => screen.window == 0,
        };
        window && self.core.memory[0x11] & 1 != 0
    }

    pub(crate) fn print(&mut self, o: &mut Events, mut text: &str) -> Step<()> {
        if let Some((_, held)) = &mut self.held {
            held.push_str(text);
            return Ok(());
        }
        if let Some(&table) = self.state.tables.last() {
            let mut at = table.address.wrapping_add(2).wrapping_add(table.count);
            for c in text.chars() {
                let code = self.texts().zscii(c).unwrap_or(b'?');
                self.set_byte(o, at, code)?;
                at = at.wrapping_add(1);
            }
            let count = at.wrapping_sub(table.address).wrapping_sub(2);
            if let Some(table) = self.state.tables.last_mut() {
                table.count = count;
            }
            return Ok(());
        }
        if self.state.screen.on && self.counts_lines() {
            text = self.count_lines(text);
        }
        let shown = self.config.text && self.layout.version != 6;
        let screen = &mut self.state.screen;
        if screen.on {
            if self.config.text && self.layout.version == 6 && !text.is_empty() {
                let window = screen.window as u8;
                match self.output.windows.last_mut() {
                    Some((last, before)) if *last == window => before.push_str(text),
                    _ => self.output.windows.push((window, text.into())),
                }
            }
            match screen.window {
                0 if self.config.text => self.output.text.push_str(text),
                0 => {}
                window => {
                    let window = &mut screen.windows[window];
                    for c in text.chars() {
                        if c == '\n' {
                            window[ROW] = (window[ROW] + 1).min(window[HEIGHT].max(1));
                            window[COLUMN] = 1;
                        } else if window[COLUMN] <= window[WIDTH] {
                            if shown && window[ROW] <= window[HEIGHT] {
                                self.upper.put(window[ROW], window[COLUMN], c);
                            }
                            window[COLUMN] += 1;
                        }
                    }
                }
            }
        }
        if self.copies() {
            self.output.transcript.push_str(text);
        }
        Ok(())
    }

    pub(crate) fn split_window(&mut self, height: u16) {
        let version = self.layout.version;
        let rows = u16::from(self.config.rows);
        let height = height.min(rows);
        let windows = &mut self.state.screen.windows;
        windows[1][HEIGHT] = height;
        if version == 6 {
            (windows[1][Y], windows[1][X]) = (1, 1);
            windows[1][WIDTH] = self.config.columns.into();
            (windows[0][Y], windows[0][HEIGHT]) = (height + 1, rows - height);
            keep_cursor(&mut windows[0]);
        } else {
            let kept = if version <= 3 { 0 } else { height };
            self.upper.blank(kept.into(), 0, true);
        }
        keep_cursor(&mut self.state.screen.windows[1]);
    }

    pub(crate) fn set_window(&mut self, number: u16) {
        let last = if self.layout.version == 6 { 7 } else { 1 };
        let screen = &mut self.state.screen;
        match number as i16 {
            window @ 0..=7 if window <= last => screen.window = window as usize,
            _ => return,
        }
        if last == 1 {
            screen.home(1);
        }
    }

    pub(crate) fn erase_window(&mut self, number: u16) {
        let screen = &mut self.state.screen;
        match number as i16 {
            -1 => {
                screen.window = 0;
                screen.home(0);
                screen.home(1);
                self.split_window(0);
            }
            -2 if self.layout.version == 6 => {}
            -2 => self.upper.blank(0, 0, true),
            number => {
                let number = if number == -3 {
                    screen.window
                } else {
                    number as u16 as usize
                };
                if number < 8 {
                    screen.home(number);
                }
                if number == 1 {
                    self.upper.blank(0, 0, true);
                }
            }
        }
    }

    /// Blank the row from the cursor in the upper window.
    pub(crate) fn erase_line(&mut self) {
        let screen = &self.state.screen;
        if screen.window == 1 && self.layout.version != 6 {
            let window = &screen.windows[1];
            let (row, column) = (usize::from(window[ROW]), usize::from(window[COLUMN]));
            if row <= self.rows() {
                self.upper.blank(row - 1, column - 1, false);
            }
        }
    }

    pub(crate) fn set_cursor(&mut self, row: u16, column: u16, window: u16) {
        let screen = &mut self.state.screen;
        // Negative rows hide and show the cursor, and only the upper window has one to move.
        if (row as i16) < 0 || self.layout.version != 6 && screen.window != 1 {
            return;
        }
        if let Some(window) = screen.find(window) {
            (window[ROW], window[COLUMN]) = (row.max(1), column.max(1));
        }
    }

    /// The row and the column. The lower window has no layout, so its cursor stays.
    pub(crate) fn cursor(&self) -> (u16, u16) {
        let screen = &self.state.screen;
        let window = &screen.windows[screen.window];
        match (self.layout.version, screen.window) {
            (6, _) | (_, 1) => (window[ROW], window[COLUMN]),
            _ => (self.config.rows.into(), 1),
        }
    }

    pub(crate) fn output_stream(
        &mut self,
        o: &mut Events,
        number: i16,
        table: u16,
        width: Option<u16>,
    ) -> Step<()> {
        match number {
            1 | -1 => self.state.screen.on = number > 0,
            2 | -2 => {
                let flags = self.byte(o, 0x11)? & !1 | u8::from(number > 0);
                self.set_byte(o, 0x11, flags)?;
            }
            3 if self.state.tables.len() == TABLES => return Err(self.fault(FaultKind::Streams)),
            3 => {
                let width = width.map(|w| match w as i16 {
                    ..0 => w.wrapping_neg(),
                    _ => self.state.screen.find(w).map_or(0, |w| w[WIDTH]),
                });
                self.state.tables.push(Table {
                    address: table,
                    count: 0,
                    width,
                });
            }
            -3 => {
                if let Some(table) = self.state.tables.pop() {
                    self.close(o, table)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Write what precedes the text in a table of stream 3.
    fn close(&mut self, o: &mut Events, table: Table) -> Step<()> {
        if self.layout.version == 6 {
            self.set_word(o, 0x30, table.count)?;
        }
        let Some(width) = table.width else {
            return self.set_word(o, table.address, table.count);
        };
        // Formatted text (see print_form) has the size of each line before it and 0 at the end.
        let start = usize::from(table.address) + 2;
        let text = &self.core.memory[..self.limit];
        let text = text.get(start..start + usize::from(table.count));
        let text = text.map(<[u8]>::to_vec);
        let text = self.check(text, FaultKind::Read)?;
        self.reads(o, start as u32, table.count.into());
        let mut at = table.address;
        for mut rest in text.split(|&c| c == 13) {
            loop {
                let width = usize::from(width.max(1));
                let (line, more) = match rest.get(..=width) {
                    None => (rest, None),
                    Some(start) => match start.iter().rposition(|&c| c == b' ') {
                        Some(space) => (&rest[..space], Some(&rest[space + 1..])),
                        None => (&rest[..width], Some(&rest[width..])),
                    },
                };
                self.set_word(o, at, line.len() as u16)?;
                at = at.wrapping_add(2);
                for &c in line {
                    self.set_byte(o, at, c)?;
                    at = at.wrapping_add(1);
                }
                match more {
                    Some(more) => rest = more,
                    None => break,
                }
            }
        }
        self.set_word(o, at, 0)
    }
}
