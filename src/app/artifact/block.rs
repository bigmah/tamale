//! What an artifact is laid out from: rows of styled text that know where in them the
//! controls are, so blocks can be framed, indented and put side by side and a control is
//! still found where it ended up.

use openui::parts::FormInfo;
use openui::{Act, Value};
use ratatui::style::Style;
use ratatui::text::Span;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::markdown::{push_text, spans_width};

pub(super) type Row = Vec<Span<'static>>;

/// A form a button is in: what it sends, and the place that says sending was tried.
#[derive(Clone, Debug)]
pub(super) struct InForm {
    pub info: Rc<FormInfo>,
    pub tried: String,
}

/// Where typed text goes.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Field {
    /// A `$variable`, as it's typed.
    Var { name: String, number: bool },
    /// A draft kept under the control's key. Enter sends it as being about the part of the
    /// lesson that `marker` names, as the answer to `question` if it's one.
    Draft {
        marker: String,
        question: Option<String>,
    },
}

/// What using a control does.
#[derive(Clone, Debug)]
pub(super) enum Does {
    Nothing,
    Run(Vec<Act>, Option<InForm>),
    /// Remembers a number under a key: the tab that's shown, a section that's open.
    Place(String, usize),
    Write(String, Value),
    Edit {
        field: Field,
        text: String,
        lines: bool,
    },
    Copy(String),
    /// Opens a picture or a recording that's a file on this machine.
    OpenFile(String),
    /// Goes back to the top, as to a lesson's next part.
    Top,
    Many(Vec<Does>),
}

/// A control, and where it is in its block.
#[derive(Clone, Debug)]
pub(super) struct Hit {
    pub key: String,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub does: Does,
    /// What ← and → do while it has the keyboard.
    pub sides: Option<Box<(Does, Does)>>,
    /// Whether Tab stops at it; the others are for the mouse.
    pub stop: bool,
    /// Whether it's drawn filled while it has the keyboard, rather than marked at the edge.
    pub fill: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Block {
    pub rows: Vec<Row>,
    pub hits: Vec<Hit>,
}

pub(super) fn pad(row: &mut Row, width: usize) {
    let used = spans_width(row);
    if used < width {
        row.push(Span::raw(" ".repeat(width - used)));
    }
}

/// `row` cut to `width` columns.
pub(super) fn clip(row: Row, width: usize) -> Row {
    if spans_width(&row) <= width {
        return row;
    }
    let mut out = Row::new();
    let mut used = 0;
    for span in row {
        for g in span.content.graphemes(true) {
            used += g.width();
            if used > width {
                return out;
            }
            push_text(&mut out, g, span.style);
        }
    }
    out
}

impl Block {
    pub fn of(rows: Vec<Row>) -> Self {
        Self {
            rows,
            hits: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn width(&self) -> usize {
        self.rows
            .iter()
            .map(|r| {
                let text: String = r.iter().map(|s| s.content.as_ref()).collect();
                // Trailing space is only room, unless it's coloured.
                match r.last() {
                    Some(last) if last.style.bg.is_some() => text.width(),
                    _ => text.trim_end().width(),
                }
            })
            .max()
            .unwrap_or(0)
    }

    pub fn push(&mut self, row: Row) {
        self.rows.push(row);
    }

    /// Makes the whole block a control.
    pub fn hit(mut self, key: &str, does: Does) -> Self {
        let (w, h) = (self.width(), self.rows.len());
        self.hits.push(Hit {
            key: key.to_string(),
            x: 0,
            y: 0,
            w,
            h,
            does,
            sides: None,
            stop: true,
            fill: true,
        });
        self
    }

    /// The same, one that ← and → change; it's marked at the edge.
    pub fn hit_sides(self, key: &str, does: Does, left: Does, right: Does) -> Self {
        let mut block = self.hit(key, does);
        if let Some(hit) = block.hits.last_mut() {
            hit.sides = Some(Box::new((left, right)));
            hit.fill = false;
        }
        block
    }

    /// Puts `other` under this.
    pub fn append(&mut self, other: Block) {
        let y = self.rows.len();
        self.rows.extend(other.rows);
        self.hits.extend(other.hits.into_iter().map(|mut h| {
            h.y += y;
            h
        }));
    }

    /// Puts `other` under this, after `gap` empty rows when there's something above it.
    pub fn stack(&mut self, other: Block, gap: usize) {
        if other.is_empty() {
            return;
        }
        if !self.is_empty() {
            self.rows.extend(vec![Row::new(); gap]);
        }
        self.append(other);
    }

    /// Starts the first row with `first` and the others with `rest`, as wide as each other.
    pub fn indent(mut self, first: Span<'static>, rest: Span<'static>) -> Self {
        let by = first.content.width();
        for (i, row) in self.rows.iter_mut().enumerate() {
            row.insert(0, if i == 0 { first.clone() } else { rest.clone() });
        }
        for hit in &mut self.hits {
            hit.x += by;
        }
        self
    }

    /// A box `width` wide around this, which was laid out four columns narrower.
    pub fn frame(self, width: usize, style: Style, title: Option<Row>) -> Self {
        let inner = width.saturating_sub(4);
        let line = |s: String| Span::styled(s, style);
        let mut top = vec![line("╭─".into())];
        let mut used = 2;
        if let Some(title) = title {
            used += spans_width(&title) + 2;
            top.push(Span::raw(" "));
            top.extend(title);
            top.push(Span::raw(" "));
        }
        top.push(line(format!(
            "{}╮",
            "─".repeat(width.saturating_sub(used + 1))
        )));
        let mut rows = vec![top];
        for mut row in self.rows {
            row = clip(row, inner);
            pad(&mut row, inner);
            row.insert(0, line("│ ".into()));
            row.push(line(" │".into()));
            rows.push(row);
        }
        rows.push(vec![line(format!(
            "╰{}╯",
            "─".repeat(width.saturating_sub(2))
        ))]);
        let hits = self
            .hits
            .into_iter()
            .map(|mut h| {
                h.x += 2;
                h.y += 1;
                h
            })
            .collect();
        Self { rows, hits }
    }

    /// Blocks next to each other, each in a column of its own width.
    pub fn beside(blocks: Vec<(Block, usize)>, gap: usize) -> Self {
        let height = blocks.iter().map(|(b, _)| b.rows.len()).max().unwrap_or(0);
        let mut out = Block::of(vec![Row::new(); height]);
        let mut x = 0;
        for (i, (block, width)) in blocks.into_iter().enumerate() {
            if i > 0 {
                x += gap;
            }
            for (y, row) in block.rows.into_iter().enumerate() {
                pad(&mut out.rows[y], x);
                out.rows[y].extend(clip(row, width));
            }
            out.hits.extend(block.hits.into_iter().map(|mut h| {
                h.x += x;
                h
            }));
            x += width;
        }
        out
    }

    /// Blocks along a line, going on below when it's full.
    pub fn flow(blocks: Vec<Block>, width: usize, gap: usize, between: usize) -> Self {
        let mut out = Block::default();
        let mut line: Vec<(Block, usize)> = Vec::new();
        let mut used = 0;
        for block in blocks.into_iter().filter(|b| !b.is_empty()) {
            let w = block.width().min(width);
            if !line.is_empty() && used + gap + w > width {
                out.stack(Block::beside(std::mem::take(&mut line), gap), between);
                used = 0;
            }
            used += w + if line.is_empty() { 0 } else { gap };
            line.push((block, w));
        }
        if !line.is_empty() {
            out.stack(Block::beside(line, gap), between);
        }
        out
    }
}
