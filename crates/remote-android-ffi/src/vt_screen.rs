// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use std::collections::VecDeque;

pub const DEFAULT_FG_ARGB: u32 = 0xFFF8_FAFC;
pub const DEFAULT_BG_ARGB: u32 = 0xFF0B_1220;

pub const ATTR_BOLD: u8 = 0x01;
pub const ATTR_UNDERLINE: u8 = 0x02;
pub const ATTR_INVERSE: u8 = 0x04;
pub const ATTR_CURSOR: u8 = 0x80;

const MAX_CSI_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VtCell {
    pub ch: char,
    pub fg_argb: u32,
    pub bg_argb: u32,
    pub attrs: u8,
}

impl Default for VtCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg_argb: DEFAULT_FG_ARGB,
            bg_argb: DEFAULT_BG_ARGB,
            attrs: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Ground,
    Esc,
    Charset,
    Csi,
    Osc,
    OscEsc,
}

#[derive(Debug, Clone)]
struct SavedScreenState {
    grid: Vec<Vec<VtCell>>,
    cursor_col: u16,
    cursor_row: u16,
    cur_fg: u32,
    cur_bg: u32,
    cur_attrs: u8,
}

pub struct VtScreen {
    cols: u16,
    rows: u16,
    max_scrollback: usize,
    grid: Vec<Vec<VtCell>>,
    scrollback: VecDeque<Vec<VtCell>>,
    alt_saved: Option<SavedScreenState>,
    in_alt_screen: bool,
    cursor_col: u16,
    cursor_row: u16,
    saved_cursor: (u16, u16),
    cursor_visible: bool,
    scroll_top: u16,
    scroll_bottom: u16,
    cur_fg: u32,
    cur_bg: u32,
    cur_attrs: u8,
    wrap_pending: bool,
    state: ParserState,
    csi_buf: Vec<u8>,
    utf8_buf: [u8; 4],
    utf8_len: usize,
    utf8_need: usize,
}

impl VtScreen {
    pub fn new(cols: u16, rows: u16, max_scrollback: usize) -> Self {
        let c = cols.clamp(4, 512);
        let r = rows.clamp(2, 256);
        Self {
            cols: c,
            rows: r,
            max_scrollback,
            grid: Self::blank_grid(c, r, DEFAULT_BG_ARGB),
            scrollback: VecDeque::new(),
            alt_saved: None,
            in_alt_screen: false,
            cursor_col: 0,
            cursor_row: 0,
            saved_cursor: (0, 0),
            cursor_visible: true,
            scroll_top: 0,
            scroll_bottom: r - 1,
            cur_fg: DEFAULT_FG_ARGB,
            cur_bg: DEFAULT_BG_ARGB,
            cur_attrs: 0,
            wrap_pending: false,
            state: ParserState::Ground,
            csi_buf: Vec::with_capacity(MAX_CSI_BYTES),
            utf8_buf: [0; 4],
            utf8_len: 0,
            utf8_need: 0,
        }
    }

    pub fn dimensions(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    pub fn cursor_position(&self) -> (u16, u16, bool) {
        (self.cursor_col, self.cursor_row, self.cursor_visible)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let new_c = cols.clamp(4, 512);
        let new_r = rows.clamp(2, 256);
        if new_c == self.cols && new_r == self.rows {
            return;
        }
        self.resize_grid_force(new_c, new_r);
    }

    fn resize_grid_force(&mut self, new_c: u16, new_r: u16) {
        let old_r = self.grid.len();
        let old_c = self.grid.first().map(Vec::len).unwrap_or(0);
        let mut new_grid = Self::blank_grid(new_c, new_r, DEFAULT_BG_ARGB);
        let copy_r = old_r.min(usize::from(new_r));
        let copy_c = old_c.min(usize::from(new_c));
        for (y, dst_row) in new_grid.iter_mut().enumerate().take(copy_r) {
            if let Some(src_row) = self.grid.get(y) {
                let row_copy = copy_c.min(src_row.len());
                dst_row[..row_copy].copy_from_slice(&src_row[..row_copy]);
            }
        }
        self.cols = new_c;
        self.rows = new_r;
        self.grid = new_grid;
        self.cursor_col = self.cursor_col.min(new_c - 1);
        self.cursor_row = self.cursor_row.min(new_r - 1);
        self.scroll_top = 0;
        self.scroll_bottom = new_r - 1;
        self.wrap_pending = false;
    }

    pub fn cell_at(&self, col: u16, row: u16) -> VtCell {
        self.grid
            .get(usize::from(row))
            .and_then(|r| r.get(usize::from(col)))
            .copied()
            .unwrap_or_default()
    }

    pub fn row_text(&self, row: u16) -> String {
        let Some(cells) = self.grid.get(usize::from(row)) else {
            return String::new();
        };
        cells.iter().map(|c| c.ch).collect()
    }

    pub fn pack_visible_cells(&self, scroll_offset: usize) -> Vec<i32> {
        let cols_usize = usize::from(self.cols);
        let rows_usize = usize::from(self.rows);
        let mut out = Vec::with_capacity(cols_usize * rows_usize * 4);
        let clamped_off = if self.in_alt_screen {
            0
        } else {
            scroll_offset.min(self.scrollback.len())
        };
        let sb_len = self.scrollback.len();
        let total_virtual_start = sb_len.saturating_sub(clamped_off);

        for r in 0..rows_usize {
            let v_idx = total_virtual_start + r;
            let row_slice = if v_idx < sb_len {
                self.scrollback.get(v_idx)
            } else {
                self.grid.get(v_idx - sb_len)
            };

            for c in 0..cols_usize {
                let cell = row_slice
                    .and_then(|rs| rs.get(c))
                    .copied()
                    .unwrap_or_default();
                let (mut fg, mut bg) = (cell.fg_argb, cell.bg_argb);
                if cell.attrs & ATTR_INVERSE != 0 {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let mut flags = cell.attrs;
                if clamped_off == 0
                    && self.cursor_visible
                    && r == usize::from(self.cursor_row)
                    && c == usize::from(self.cursor_col)
                {
                    flags |= ATTR_CURSOR;
                }
                out.push(cell.ch as i32);
                out.push(fg as i32);
                out.push(bg as i32);
                out.push(i32::from(flags));
            }
        }
        out
    }

    pub fn encode_special_key(key: &str, ctrl: bool, alt: bool) -> Vec<u8> {
        let base: Vec<u8> = match key {
            "ESC" => vec![0x1b],
            "TAB" => vec![b'\t'],
            "ENTER" => vec![b'\r'],
            "BS" => vec![0x7f],
            "DEL" => b"\x1b[3~".to_vec(),
            "UP" => b"\x1b[A".to_vec(),
            "DOWN" => b"\x1b[B".to_vec(),
            "RIGHT" => b"\x1b[C".to_vec(),
            "LEFT" => b"\x1b[D".to_vec(),
            "HOME" => b"\x1b[H".to_vec(),
            "END" => b"\x1b[F".to_vec(),
            "PGUP" => b"\x1b[5~".to_vec(),
            "PGDN" => b"\x1b[6~".to_vec(),
            "F1" => b"\x1bOP".to_vec(),
            "F2" => b"\x1bOQ".to_vec(),
            "F3" => b"\x1bOR".to_vec(),
            "F4" => b"\x1bOS".to_vec(),
            "F5" => b"\x1b[15~".to_vec(),
            "F6" => b"\x1b[17~".to_vec(),
            "F7" => b"\x1b[18~".to_vec(),
            "F8" => b"\x1b[19~".to_vec(),
            "F9" => b"\x1b[20~".to_vec(),
            "F10" => b"\x1b[21~".to_vec(),
            "F11" => b"\x1b[23~".to_vec(),
            "F12" => b"\x1b[24~".to_vec(),
            other => {
                if ctrl && other.len() == 1 {
                    let b = other.as_bytes()[0];
                    let code = match b {
                        b'a'..=b'z' => b - b'a' + 1,
                        b'A'..=b'Z' => b - b'A' + 1,
                        b'@' | b' ' => 0,
                        b'[' => 27,
                        b'\\' => 28,
                        b']' => 29,
                        b'^' => 30,
                        b'_' | b'/' => 31,
                        _ => b,
                    };
                    vec![code]
                } else {
                    other.as_bytes().to_vec()
                }
            }
        };
        if alt && base.first() != Some(&0x1b) {
            let mut out = Vec::with_capacity(1 + base.len());
            out.push(0x1b);
            out.extend_from_slice(&base);
            out
        } else {
            base
        }
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.utf8_need > 0 {
                if (b & 0b1100_0000) == 0b1000_0000 {
                    self.utf8_buf[self.utf8_len] = b;
                    self.utf8_len += 1;
                    if self.utf8_len == self.utf8_need {
                        let ch = std::str::from_utf8(&self.utf8_buf[..self.utf8_len])
                            .ok()
                            .and_then(|s| s.chars().next())
                            .unwrap_or('\u{FFFD}');
                        self.utf8_len = 0;
                        self.utf8_need = 0;
                        self.put_char(ch);
                    }
                    continue;
                } else {
                    self.utf8_len = 0;
                    self.utf8_need = 0;
                    self.put_char('\u{FFFD}');
                }
            }

            match self.state {
                ParserState::Ground => self.feed_ground(b),
                ParserState::Esc => self.feed_esc(b),
                ParserState::Charset => {
                    self.state = ParserState::Ground;
                }
                ParserState::Csi => self.feed_csi(b),
                ParserState::Osc => {
                    if b == 0x07 {
                        self.state = ParserState::Ground;
                    } else if b == 0x1b {
                        self.state = ParserState::OscEsc;
                    }
                }
                ParserState::OscEsc => {
                    self.state = ParserState::Ground;
                }
            }
        }
    }

    fn feed_ground(&mut self, b: u8) {
        match b {
            0x1b => {
                self.state = ParserState::Esc;
            }
            b'\r' => {
                self.cursor_col = 0;
                self.wrap_pending = false;
            }
            b'\n' | 0x0b | 0x0c => {
                self.wrap_pending = false;
                self.line_feed();
            }
            0x08 => {
                self.wrap_pending = false;
                self.cursor_col = self.cursor_col.saturating_sub(1);
            }
            b'\t' => {
                self.wrap_pending = false;
                let next_tab = ((self.cursor_col / 8) + 1) * 8;
                self.cursor_col = next_tab.min(self.cols - 1);
            }
            0x00..=0x1f | 0x7f => {}
            0x20..=0x7e => self.put_char(b as char),
            0xc2..=0xdf => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_need = 2;
            }
            0xe0..=0xef => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_need = 3;
            }
            0xf0..=0xf4 => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_need = 4;
            }
            _ => self.put_char('\u{FFFD}'),
        }
    }

    fn feed_esc(&mut self, b: u8) {
        match b {
            b'[' => {
                self.csi_buf.clear();
                self.state = ParserState::Csi;
            }
            b']' => {
                self.state = ParserState::Osc;
            }
            b'(' | b')' | b'*' | b'+' => {
                self.state = ParserState::Charset;
            }
            b'7' => {
                self.saved_cursor = (self.cursor_col, self.cursor_row);
                self.state = ParserState::Ground;
            }
            b'8' => {
                self.cursor_col = self.saved_cursor.0.min(self.cols - 1);
                self.cursor_row = self.saved_cursor.1.min(self.rows - 1);
                self.wrap_pending = false;
                self.state = ParserState::Ground;
            }
            b'D' => {
                self.line_feed();
                self.state = ParserState::Ground;
            }
            b'M' => {
                self.reverse_index();
                self.state = ParserState::Ground;
            }
            b'c' => {
                *self = Self::new(self.cols, self.rows, self.max_scrollback);
            }
            _ => {
                self.state = ParserState::Ground;
            }
        }
    }

    fn feed_csi(&mut self, b: u8) {
        if (0x40..=0x7e).contains(&b) {
            let params_raw = self.csi_buf.clone();
            self.csi_buf.clear();
            self.state = ParserState::Ground;
            self.dispatch_csi(&params_raw, b as char);
        } else if self.csi_buf.len() < MAX_CSI_BYTES {
            self.csi_buf.push(b);
        } else {
            self.csi_buf.clear();
            self.state = ParserState::Ground;
        }
    }

    fn dispatch_csi(&mut self, raw: &[u8], final_ch: char) {
        let is_private = raw.first() == Some(&b'?');
        let slice = if is_private { &raw[1..] } else { raw };
        let params: Vec<u16> = if slice.is_empty() {
            Vec::new()
        } else {
            slice
                .split(|&c| c == b';' || c == b':')
                .map(|part| {
                    std::str::from_utf8(part)
                        .ok()
                        .and_then(|s| s.parse::<u16>().ok())
                        .unwrap_or(0)
                })
                .collect()
        };
        let p0 = |def: u16| params.first().copied().filter(|&v| v > 0).unwrap_or(def);
        let p1 = |def: u16| params.get(1).copied().filter(|&v| v > 0).unwrap_or(def);

        if is_private {
            let set = final_ch == 'h';
            if final_ch == 'h' || final_ch == 'l' {
                for &mode in &params {
                    match mode {
                        25 => self.cursor_visible = set,
                        47 | 1047 | 1049 => self.set_alt_screen(set),
                        _ => {}
                    }
                }
            }
            return;
        }

        self.wrap_pending = false;
        match final_ch {
            'A' => self.cursor_row = self.cursor_row.saturating_sub(p0(1)),
            'B' => self.cursor_row = self.cursor_row.saturating_add(p0(1)).min(self.rows - 1),
            'C' => self.cursor_col = self.cursor_col.saturating_add(p0(1)).min(self.cols - 1),
            'D' => self.cursor_col = self.cursor_col.saturating_sub(p0(1)),
            'E' => {
                self.cursor_row = self.cursor_row.saturating_add(p0(1)).min(self.rows - 1);
                self.cursor_col = 0;
            }
            'F' => {
                self.cursor_row = self.cursor_row.saturating_sub(p0(1));
                self.cursor_col = 0;
            }
            'G' => self.cursor_col = p0(1).saturating_sub(1).min(self.cols - 1),
            'd' => self.cursor_row = p0(1).saturating_sub(1).min(self.rows - 1),
            'H' | 'f' => {
                self.cursor_row = p0(1).saturating_sub(1).min(self.rows - 1);
                self.cursor_col = p1(1).saturating_sub(1).min(self.cols - 1);
            }
            'J' => self.erase_display(params.first().copied().unwrap_or(0)),
            'K' => self.erase_line(params.first().copied().unwrap_or(0)),
            'L' => self.insert_lines(p0(1)),
            'M' => self.delete_lines(p0(1)),
            'P' => self.delete_chars(p0(1)),
            'X' => self.erase_chars(p0(1)),
            'S' => {
                for _ in 0..p0(1) {
                    self.scroll_up_region();
                }
            }
            'T' => {
                for _ in 0..p0(1) {
                    self.scroll_down_region();
                }
            }
            'r' => {
                let top = p0(1).saturating_sub(1).min(self.rows - 1);
                let bot = p1(self.rows).saturating_sub(1).min(self.rows - 1);
                if top < bot {
                    self.scroll_top = top;
                    self.scroll_bottom = bot;
                } else {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                }
                self.cursor_col = 0;
                self.cursor_row = 0;
            }
            's' => self.saved_cursor = (self.cursor_col, self.cursor_row),
            'u' => {
                self.cursor_col = self.saved_cursor.0.min(self.cols - 1);
                self.cursor_row = self.saved_cursor.1.min(self.rows - 1);
            }
            'm' => self.apply_sgr(&params),
            _ => {}
        }
    }

    fn set_alt_screen(&mut self, enable: bool) {
        if enable && !self.in_alt_screen {
            self.alt_saved = Some(SavedScreenState {
                grid: self.grid.clone(),
                cursor_col: self.cursor_col,
                cursor_row: self.cursor_row,
                cur_fg: self.cur_fg,
                cur_bg: self.cur_bg,
                cur_attrs: self.cur_attrs,
            });
            self.in_alt_screen = true;
            self.grid = Self::blank_grid(self.cols, self.rows, DEFAULT_BG_ARGB);
            self.cursor_col = 0;
            self.cursor_row = 0;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        } else if !enable && self.in_alt_screen {
            self.in_alt_screen = false;
            if let Some(saved) = self.alt_saved.take() {
                self.grid = saved.grid;
                self.resize_grid_force(self.cols, self.rows);
                self.cursor_col = saved.cursor_col.min(self.cols - 1);
                self.cursor_row = saved.cursor_row.min(self.rows - 1);
                self.cur_fg = saved.cur_fg;
                self.cur_bg = saved.cur_bg;
                self.cur_attrs = saved.cur_attrs;
            }
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        }
    }

    fn put_char(&mut self, ch: char) {
        if self.wrap_pending {
            self.cursor_col = 0;
            self.line_feed();
            self.wrap_pending = false;
        }
        let r = usize::from(self.cursor_row);
        let c = usize::from(self.cursor_col);
        if let Some(cell) = self.grid.get_mut(r).and_then(|row| row.get_mut(c)) {
            *cell = VtCell {
                ch,
                fg_argb: self.cur_fg,
                bg_argb: self.cur_bg,
                attrs: self.cur_attrs,
            };
        }
        if self.cursor_col + 1 < self.cols {
            self.cursor_col += 1;
        } else {
            self.wrap_pending = true;
        }
    }

    fn line_feed(&mut self) {
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region();
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cursor_row == self.scroll_top {
            self.scroll_down_region();
        } else {
            self.cursor_row = self.cursor_row.saturating_sub(1);
        }
    }

    fn scroll_up_region(&mut self) {
        let top = usize::from(self.scroll_top);
        let bot = usize::from(self.scroll_bottom);
        if top >= self.grid.len() || bot >= self.grid.len() || top > bot {
            return;
        }
        let removed = self.grid.remove(top);
        if top == 0 && !self.in_alt_screen && self.max_scrollback > 0 {
            if self.scrollback.len() >= self.max_scrollback {
                self.scrollback.pop_front();
            }
            self.scrollback.push_back(removed);
        }
        self.grid
            .insert(bot, Self::blank_row(self.cols, self.cur_bg));
    }

    fn scroll_down_region(&mut self) {
        let top = usize::from(self.scroll_top);
        let bot = usize::from(self.scroll_bottom);
        if top >= self.grid.len() || bot >= self.grid.len() || top > bot {
            return;
        }
        self.grid.remove(bot);
        self.grid
            .insert(top, Self::blank_row(self.cols, self.cur_bg));
    }

    fn erase_display(&mut self, mode: u16) {
        let blank = VtCell {
            bg_argb: self.cur_bg,
            ..VtCell::default()
        };
        let cur_r = usize::from(self.cursor_row);
        let cur_c = usize::from(self.cursor_col);
        match mode {
            0 => {
                if let Some(row) = self.grid.get_mut(cur_r) {
                    for cell in row.iter_mut().skip(cur_c) {
                        *cell = blank;
                    }
                }
                for row in self.grid.iter_mut().skip(cur_r + 1) {
                    row.fill(blank);
                }
            }
            1 => {
                for row in self.grid.iter_mut().take(cur_r) {
                    row.fill(blank);
                }
                if let Some(row) = self.grid.get_mut(cur_r) {
                    for cell in row.iter_mut().take(cur_c + 1) {
                        *cell = blank;
                    }
                }
            }
            2 | 3 => {
                for row in &mut self.grid {
                    row.fill(blank);
                }
                if mode == 3 {
                    self.scrollback.clear();
                }
            }
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: u16) {
        let blank = VtCell {
            bg_argb: self.cur_bg,
            ..VtCell::default()
        };
        let cur_r = usize::from(self.cursor_row);
        let cur_c = usize::from(self.cursor_col);
        let Some(row) = self.grid.get_mut(cur_r) else {
            return;
        };
        match mode {
            0 => {
                for cell in row.iter_mut().skip(cur_c) {
                    *cell = blank;
                }
            }
            1 => {
                for cell in row.iter_mut().take(cur_c + 1) {
                    *cell = blank;
                }
            }
            2 => row.fill(blank),
            _ => {}
        }
    }

    fn insert_lines(&mut self, count: u16) {
        let r = usize::from(self.cursor_row);
        let bot = usize::from(self.scroll_bottom);
        if r > bot || bot >= self.grid.len() {
            return;
        }
        for _ in 0..count {
            self.grid.remove(bot);
            self.grid.insert(r, Self::blank_row(self.cols, self.cur_bg));
        }
    }

    fn delete_lines(&mut self, count: u16) {
        let r = usize::from(self.cursor_row);
        let bot = usize::from(self.scroll_bottom);
        if r > bot || bot >= self.grid.len() {
            return;
        }
        for _ in 0..count {
            self.grid.remove(r);
            self.grid
                .insert(bot, Self::blank_row(self.cols, self.cur_bg));
        }
    }

    fn delete_chars(&mut self, count: u16) {
        let r = usize::from(self.cursor_row);
        let c = usize::from(self.cursor_col);
        let Some(row) = self.grid.get_mut(r) else {
            return;
        };
        let n = usize::from(count).min(row.len().saturating_sub(c));
        for _ in 0..n {
            row.remove(c);
            row.push(VtCell {
                bg_argb: self.cur_bg,
                ..VtCell::default()
            });
        }
    }

    fn erase_chars(&mut self, count: u16) {
        let r = usize::from(self.cursor_row);
        let c = usize::from(self.cursor_col);
        let Some(row) = self.grid.get_mut(r) else {
            return;
        };
        let end = (c + usize::from(count)).min(row.len());
        for cell in &mut row[c..end] {
            *cell = VtCell {
                bg_argb: self.cur_bg,
                ..VtCell::default()
            };
        }
    }

    fn apply_sgr(&mut self, params: &[u16]) {
        if params.is_empty() {
            self.reset_sgr();
            return;
        }
        let mut idx = 0usize;
        while idx < params.len() {
            match params[idx] {
                0 => self.reset_sgr(),
                1 => self.cur_attrs |= ATTR_BOLD,
                4 => self.cur_attrs |= ATTR_UNDERLINE,
                7 => self.cur_attrs |= ATTR_INVERSE,
                22 => self.cur_attrs &= !ATTR_BOLD,
                24 => self.cur_attrs &= !ATTR_UNDERLINE,
                27 => self.cur_attrs &= !ATTR_INVERSE,
                30..=37 => self.cur_fg = ansi_16_argb(params[idx] - 30),
                39 => self.cur_fg = DEFAULT_FG_ARGB,
                40..=47 => self.cur_bg = ansi_16_argb(params[idx] - 40),
                49 => self.cur_bg = DEFAULT_BG_ARGB,
                90..=97 => self.cur_fg = ansi_16_argb(params[idx] - 90 + 8),
                100..=107 => self.cur_bg = ansi_16_argb(params[idx] - 100 + 8),
                38 | 48 => {
                    let is_fg = params[idx] == 38;
                    if let Some(&mode) = params.get(idx + 1) {
                        if mode == 5 {
                            if let Some(&color_idx) = params.get(idx + 2) {
                                let argb = xterm_256_argb(color_idx as u8);
                                if is_fg {
                                    self.cur_fg = argb;
                                } else {
                                    self.cur_bg = argb;
                                }
                                idx += 3;
                                continue;
                            }
                        } else if mode == 2 {
                            if let (Some(&r), Some(&g), Some(&b)) = (
                                params.get(idx + 2),
                                params.get(idx + 3),
                                params.get(idx + 4),
                            ) {
                                let argb = 0xFF00_0000
                                    | (u32::from(r & 0xFF) << 16)
                                    | (u32::from(g & 0xFF) << 8)
                                    | u32::from(b & 0xFF);
                                if is_fg {
                                    self.cur_fg = argb;
                                } else {
                                    self.cur_bg = argb;
                                }
                                idx += 5;
                                continue;
                            }
                        }
                    }
                }
                _ => {}
            }
            idx += 1;
        }
    }

    fn reset_sgr(&mut self) {
        self.cur_fg = DEFAULT_FG_ARGB;
        self.cur_bg = DEFAULT_BG_ARGB;
        self.cur_attrs = 0;
    }

    fn blank_row(cols: u16, bg: u32) -> Vec<VtCell> {
        vec![
            VtCell {
                bg_argb: bg,
                ..VtCell::default()
            };
            usize::from(cols)
        ]
    }

    fn blank_grid(cols: u16, rows: u16, bg: u32) -> Vec<Vec<VtCell>> {
        (0..rows).map(|_| Self::blank_row(cols, bg)).collect()
    }
}

fn ansi_16_argb(idx: u16) -> u32 {
    match idx {
        0 => 0xFF1E_293B,  // black (slate-800)
        1 => 0xFFEF_4444,  // red
        2 => 0xFF22_C55E,  // green
        3 => 0xFFEA_B308,  // yellow
        4 => 0xFF3B_82F6,  // blue
        5 => 0xFFA8_55F7,  // magenta
        6 => 0xFF38_BDF8,  // cyan (Stitch Sky-Cyan)
        7 => 0xFFE2_E8F0,  // white
        8 => 0xFF64_748B,  // bright black
        9 => 0xFFF8_7171,  // bright red
        10 => 0xFF4A_DE80, // bright green
        11 => 0xFFFA_CC15, // bright yellow
        12 => 0xFF60_A5FA, // bright blue
        13 => 0xFFC0_84FC, // bright magenta
        14 => 0xFF7D_D3FC, // bright cyan
        _ => 0xFFF8_FAFC,  // bright white
    }
}

fn xterm_256_argb(idx: u8) -> u32 {
    if idx < 16 {
        return ansi_16_argb(u16::from(idx));
    }
    if idx < 232 {
        let c = idx - 16;
        let r = c / 36;
        let g = (c % 36) / 6;
        let b = c % 6;
        let scale = |v: u8| if v == 0 { 0u32 } else { u32::from(55 + v * 40) };
        return 0xFF00_0000 | (scale(r) << 16) | (scale(g) << 8) | scale(b);
    }
    let gray = u32::from(8 + (idx - 232) * 10);
    0xFF00_0000 | (gray << 16) | (gray << 8) | gray
}
