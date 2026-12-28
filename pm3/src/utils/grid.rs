//! Bordered tables for `pm3 list`, `describe` and `metrics`.
//!
//! ```text
//! ┌────┬──────┬───────────┐
//! │ ID │ NAME │ STATUS    │
//! ├────┼──────┼───────────┤
//! │  1 │ api  │ ● running │
//! ├────┴──────┴───────────┤
//! │ 1 running             │
//! └───────────────────────┘
//! ```
//!
//! The frame comes from [`ui::glyphs`]: square box drawing that the console
//! fonts of Windows and PuTTY have, or `+-|` in ASCII. Colours only where
//! stdout gets them. One column can give way when the terminal is narrow:
//! its text is cut with `…` or wrapped onto more lines.

use crate::ui;
use crossterm::style::Color;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// What a column does when the table is wider than the terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Give {
    /// Keeps its width.
    No,
    /// Cut to fit, ending in `…`.
    Cut,
    /// Wrapped onto more lines.
    Wrap,
}

pub struct Column {
    head: String,
    align: Align,
    give: Give,
}

impl Column {
    pub fn left(head: impl Into<String>) -> Self {
        Self {
            head: head.into(),
            align: Align::Left,
            give: Give::No,
        }
    }
    pub fn right(head: impl Into<String>) -> Self {
        Self {
            align: Align::Right,
            ..Self::left(head)
        }
    }
    pub fn give(mut self, give: Give) -> Self {
        self.give = give;
        self
    }
}

#[derive(Clone)]
pub struct Cell {
    pub text: String,
    pub color: Option<Color>,
    pub bold: bool,
}

impl Cell {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: None,
            bold: false,
        }
    }
    pub fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
}

pub type Part = (String, Option<Color>);

/// Lines under the rows, each made of coloured parts. A line wider than the
/// terminal breaks between parts.
pub struct Footer {
    lines: Vec<Vec<Part>>,
    /// Parts kept to the right of the first line, when there is room.
    right: Vec<Part>,
}

impl Footer {
    /// One line of coloured parts.
    pub fn new(parts: &[Part]) -> Self {
        Self::lines(&[parts])
    }
    pub fn lines(lines: &[&[Part]]) -> Self {
        Self {
            lines: lines.iter().map(|l| l.to_vec()).collect(),
            right: Vec::new(),
        }
    }
    /// One line: `left` at the start, `right` at the end.
    pub fn split(left: &[Part], right: &[Part]) -> Self {
        Self {
            lines: vec![left.to_vec()],
            right: right.to_vec(),
        }
    }
    /// The first line, with its right-hand parts after it.
    pub fn first_line(&self) -> Vec<Part> {
        let mut line = self.lines.first().cloned().unwrap_or_default();
        if !self.right.is_empty() {
            line.push(("   ".into(), None));
            line.extend(self.right.iter().cloned());
        }
        line
    }

    fn width(&self) -> usize {
        let right = plain(&self.right).width();
        self.lines
            .iter()
            .enumerate()
            .map(|(i, l)| plain(l).width() + if i == 0 && right > 0 { right + 2 } else { 0 })
            .max()
            .unwrap_or(0)
    }
    /// The lines as (plain, painted), none wider than `room` where the
    /// parts allow.
    fn fit(&self, room: usize) -> Vec<(String, String)> {
        if !self.right.is_empty() {
            let (l, r) = (plain(&self.lines[0]).width(), plain(&self.right).width());
            if self.lines.len() == 1 && l + r + 2 <= room {
                let mut parts = self.lines[0].clone();
                parts.push((" ".repeat(room - l - r), None));
                parts.extend(self.right.iter().cloned());
                return Footer::new(&parts).fit(room);
            }
            let mut first = self.lines[0].clone();
            first.extend(
                self.right
                    .iter()
                    .map(|(t, c)| (format!("  {}", t.trim_start()), *c)),
            );
            let mut rest: Vec<&[Part]> = vec![&first];
            rest.extend(self.lines[1..].iter().map(Vec::as_slice));
            return Footer::lines(&rest).fit(room);
        }
        let mut out = Vec::new();
        for line in &self.lines {
            let mut current: Vec<Part> = Vec::new();
            for (text, color) in line {
                let used = plain(&current).width();
                if !current.is_empty() && used + text.width() > room {
                    out.push(std::mem::take(&mut current));
                }
                // A line does not start with a separator.
                let text = if current.is_empty() {
                    text.trim_start()
                        .trim_start_matches(ui::glyphs().dot)
                        .trim_start()
                        .to_string()
                } else {
                    text.clone()
                };
                current.push((text, *color));
            }
            out.push(current);
        }
        out.iter()
            .map(|parts| {
                let painted = parts
                    .iter()
                    .map(|(t, c)| match c {
                        Some(c) => ui::paint(t, *c),
                        None => t.clone(),
                    })
                    .collect();
                (plain(parts).trim_end().to_string(), painted)
            })
            .collect()
    }
}

fn plain(parts: &[Part]) -> String {
    parts.iter().map(|(t, _)| t.as_str()).collect()
}

/// A row of the table: cells, or a line across all columns (a project's
/// header in `pm3 ls`).
enum Row {
    Cells(Vec<Cell>),
    Section(Footer),
    /// A line between two groups of rows, the columns going on through it.
    Rule,
}

pub struct Grid {
    columns: Vec<Column>,
    rows: Vec<Row>,
    header: bool,
    footer: Option<Footer>,
}

impl Grid {
    pub fn new(columns: Vec<Column>) -> Self {
        Self {
            columns,
            rows: Vec::new(),
            header: true,
            footer: None,
        }
    }
    /// No header row (`describe`: the keys say what each row is).
    pub fn without_header(mut self) -> Self {
        self.header = false;
        self
    }
    pub fn row(&mut self, cells: Vec<Cell>) {
        debug_assert_eq!(cells.len(), self.columns.len());
        self.rows.push(Row::Cells(cells));
    }
    /// A line across all columns: `left` at the start, `right` at the end.
    pub fn section(&mut self, left: &[Part], right: &[Part]) {
        self.rows.push(Row::Section(Footer::split(left, right)));
    }
    /// A line across the columns between the rows above and below, which
    /// would otherwise follow each other without one.
    pub fn rule(&mut self) {
        self.rows.push(Row::Rule);
    }
    pub fn footer(&mut self, footer: Footer) {
        self.footer = Some(footer);
    }

    /// Width of the whole table when nothing gives way.
    pub fn natural_width(&self) -> usize {
        let widths = self.widths();
        outer(&widths).max(self.footer_outer())
    }

    fn widths(&self) -> Vec<usize> {
        let mut widths: Vec<usize> = self
            .columns
            .iter()
            .map(|c| if self.header { c.head.width() } else { 0 })
            .collect();
        for row in &self.rows {
            let Row::Cells(row) = row else {
                continue;
            };
            for (i, c) in row.iter().enumerate() {
                let w = c
                    .text
                    .split('\n')
                    .map(UnicodeWidthStr::width)
                    .max()
                    .unwrap_or(0);
                widths[i] = widths[i].max(w);
            }
        }
        widths
    }

    fn footer_outer(&self) -> usize {
        let sections = self.rows.iter().map(|r| match r {
            Row::Section(f) => f.width() + 4,
            Row::Cells(_) | Row::Rule => 0,
        });
        self.footer
            .as_ref()
            .map_or(0, |f| f.width() + 4)
            .max(sections.max().unwrap_or(0))
    }

    /// The table in at most `max_width` columns, as far as the columns that
    /// can give way allow.
    pub fn render(&self, max_width: usize) -> String {
        let g = ui::glyphs();
        let [tl, h, tm, tr, v, ml, mm, mr, bl, bm, br] = g.frame;
        let mut widths = self.widths();
        // Narrow terminal: the columns that can give way shrink, down to 8;
        // those that wrap first, as they lose nothing.
        let mut over = outer(&widths).saturating_sub(max_width);
        for give in [Give::Wrap, Give::Cut] {
            for (i, col) in self.columns.iter().enumerate() {
                if over > 0 && col.give == give {
                    let take = widths[i].saturating_sub(8).min(over);
                    widths[i] -= take;
                    over -= take;
                }
            }
        }
        // A long footer widens the last left-aligned column so the frame
        // stays closed, up to the terminal; beyond that it breaks.
        let short = self
            .footer_outer()
            .min(max_width)
            .saturating_sub(outer(&widths));
        let grow = self
            .columns
            .iter()
            .rposition(|c| c.align == Align::Left)
            .unwrap_or(widths.len().saturating_sub(1));
        if let Some(w) = widths.get_mut(grow) {
            *w += short;
        }

        let line = |left: &str, mid: &str, right: &str| -> String {
            let parts: Vec<String> = widths.iter().map(|w| h.repeat(w + 2)).collect();
            ui::dim(format!("{left}{}{right}", parts.join(mid)))
        };
        let bar = ui::dim(v);
        let inner = outer(&widths) - 4;
        let across =
            |left: &str, right: &str| ui::dim(format!("{left}{}{right}", h.repeat(inner + 2)));
        let text_lines = |out: &mut String, f: &Footer| {
            for (plain, painted) in f.fit(inner) {
                let pad = inner.saturating_sub(plain.width());
                let painted = painted.trim_end();
                out.push_str(&format!("{bar} {painted}{} {bar}\n", " ".repeat(pad)));
            }
        };
        // What the line between two rows looks like depends on whether
        // columns end above it and start below it.
        let between = |above_cells: bool, below_cells: bool| match (above_cells, below_cells) {
            (true, true) => line(ml, mm, mr),
            (true, false) => line(ml, bm, mr),
            (false, true) => line(ml, tm, mr),
            (false, false) => across(ml, mr),
        };
        let first_cells = !matches!(self.rows.first(), Some(Row::Section(_)));
        let mut out = String::new();
        if self.header || first_cells {
            out.push_str(&line(tl, tm, tr));
        } else {
            out.push_str(&across(tl, tr));
        }
        out.push('\n');
        // Whether the last thing written was a row of cells.
        let mut cells_above = None;
        if self.header {
            let cells: Vec<Cell> = self
                .columns
                .iter()
                .map(|c| Cell::new(c.head.clone()).color(Color::Cyan))
                .collect();
            self.push_row(&mut out, &cells, &widths, &bar);
            cells_above = Some(true);
        }
        for row in &self.rows {
            if matches!(row, Row::Rule) {
                // Only between something and rows of cells; the next rows
                // then follow it without a line of their own.
                if let Some(above) = cells_above {
                    out.push_str(&between(above, true));
                    out.push('\n');
                    cells_above = Some(true);
                }
                continue;
            }
            let is_cells = matches!(row, Row::Cells(_));
            match cells_above {
                Some(above) if above && is_cells => {
                    // Rows of cells follow each other without a line, except
                    // right under the header.
                    if self.header && std::ptr::eq(row, &self.rows[0]) {
                        out.push_str(&between(true, true));
                        out.push('\n');
                    }
                }
                Some(above) => {
                    out.push_str(&between(above, is_cells));
                    out.push('\n');
                }
                None => {}
            }
            match row {
                Row::Cells(cells) => self.push_row(&mut out, cells, &widths, &bar),
                Row::Section(f) => text_lines(&mut out, f),
                Row::Rule => {}
            }
            cells_above = Some(is_cells);
        }
        let last_cells = cells_above.unwrap_or(true);
        match &self.footer {
            Some(f) => {
                out.push_str(&between(last_cells, false));
                out.push('\n');
                text_lines(&mut out, f);
                out.push_str(&across(bl, br));
            }
            None if last_cells => out.push_str(&line(bl, bm, br)),
            None => out.push_str(&across(bl, br)),
        }
        out.push('\n');
        out
    }

    fn push_row(&self, out: &mut String, row: &[Cell], widths: &[usize], bar: &str) {
        // Each cell as one or more lines of at most its width: its own
        // lines (`\n`), each wrapped or cut.
        let lines: Vec<Vec<String>> = row
            .iter()
            .zip(&self.columns)
            .zip(widths)
            .map(|((cell, col), &w)| {
                cell.text
                    .split('\n')
                    .flat_map(|line| match col.give {
                        Give::Wrap => wrap(line, w),
                        _ if line.width() > w => vec![ui::fit(line, w).trim_end().to_string()],
                        _ => vec![line.to_string()],
                    })
                    .collect()
            })
            .collect();
        let height = lines.iter().map(Vec::len).max().unwrap_or(1);
        for n in 0..height {
            out.push_str(bar);
            for (i, cell) in row.iter().enumerate() {
                let text = lines[i].get(n).map(String::as_str).unwrap_or("");
                let pad = " ".repeat(widths[i].saturating_sub(text.width()));
                let mut shown = text.to_string();
                if cell.bold {
                    shown = ui::bold(shown);
                }
                if let Some(c) = cell.color {
                    shown = ui::paint(shown, c);
                }
                match self.columns[i].align {
                    Align::Left => out.push_str(&format!(" {shown}{pad} ")),
                    Align::Right => out.push_str(&format!(" {pad}{shown} ")),
                }
                out.push_str(bar);
            }
            out.push('\n');
        }
    }
}

/// Outer width of a table with these column widths: `│ a │ b │`.
fn outer(widths: &[usize]) -> usize {
    widths.iter().sum::<usize>() + 3 * widths.len() + 1
}

/// Lines of at most `width` columns, broken at spaces where possible. An
/// indented `key  value` line continues under its value.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let body = text.trim_start_matches(' ');
    let indent = text.len() - body.len();
    if indent == 0 {
        return wrap_plain(text, width);
    }
    // Where the value starts: after the first run of two or more spaces.
    let hang = body
        .find("  ")
        .map(|at| at + body[at..].len() - body[at..].trim_start_matches(' ').len())
        .map_or(indent, |v| indent + v);
    let hang = if hang * 2 > width { indent } else { hang };
    if text.width() <= width {
        return vec![text.to_string()];
    }
    if indent * 2 > width {
        return wrap_plain(text, width);
    }
    let first_room = width - indent;
    let mut lines = Vec::new();
    // The first line keeps the key; the rest go under the value.
    let mut rest = body.to_string();
    let first: Vec<String> = wrap_plain(&rest, first_room);
    lines.push(format!("{}{}", " ".repeat(indent), first[0]));
    rest = rest[first[0].len()..].trim_start().to_string();
    for l in wrap_plain(&rest, width - hang) {
        if !l.is_empty() {
            lines.push(format!("{}{l}", " ".repeat(hang)));
        }
    }
    lines
}

fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split(' ') {
        let fits = current.width() + usize::from(!current.is_empty()) + word.width() <= width;
        if !current.is_empty() && !fits {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        // A word longer than the line is split.
        for c in word.chars() {
            let cw = c.width().unwrap_or(0);
            if current.width() + cw > width {
                lines.push(std::mem::take(&mut current));
            }
            current.push(c);
        }
    }
    lines.push(current);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_breaks_at_spaces_and_splits_long_words() {
        assert_eq!(wrap("a bb ccc", 4), ["a bb", "ccc"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4), [""]);
        assert_eq!(wrap("  ab cd ef", 7), ["  ab cd", "  ef"]);
        assert_eq!(
            wrap("  key  one two three", 14),
            ["  key  one two", "       three"]
        );
    }

    #[test]
    fn a_long_footer_breaks_between_parts() {
        let mut grid = Grid::new(vec![Column::left("A"), Column::right("B")]);
        grid.row(vec![Cell::new("x"), Cell::new("1")]);
        grid.footer(Footer::new(&[
            ("3 running".into(), None),
            (" · 1 stopped".into(), None),
            ("   CPU 1.0%".into(), None),
        ]));
        let out = ui::with_look(false, &ui::UNICODE, || grid.render(18));
        assert_eq!(
            out,
            "\
┌────────────┬───┐
│ A          │ B │
├────────────┼───┤
│ x          │ 1 │
├────────────┴───┤
│ 3 running      │
│ 1 stopped      │
│ CPU 1.0%       │
└────────────────┘
",
            "\n{out}"
        );
    }

    #[test]
    fn frame_closes_around_rows_and_footer() {
        let mut grid = Grid::new(vec![
            Column::right("ID"),
            Column::left("NAME").give(Give::Cut),
        ]);
        grid.row(vec![Cell::new("1"), Cell::new("api")]);
        grid.row(vec![Cell::new("12"), Cell::new("a-very-long-name")]);
        grid.footer(Footer::new(&[("2 running".into(), None)]));
        let text = ui::with_look(false, &ui::UNICODE, || grid.render(120));
        let widths: Vec<usize> = text.lines().map(|l| l.width()).collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "{text}");
        assert!(text.contains("│  1 │ api"), "{text}");
        // Cut down to fit 18 columns.
        let narrow = ui::with_look(false, &ui::UNICODE, || grid.render(18));
        assert!(narrow.lines().all(|l| l.width() <= 18), "{narrow}");
        assert!(narrow.contains("│ a-very-l… │"), "{narrow}");
    }
}
