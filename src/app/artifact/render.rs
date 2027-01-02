//! An artifact's components as rows of styled text: the terminal's counterpart of the
//! Dioxus renderer (`openui/dioxus`), from the same library (`openui::library`).

use std::rc::Rc;

use openui::parts::{
    FormInfo, actions, figure, hunk_label, nodes, right_options, validate, var_of,
};
use openui::text::{self as t, DiffKind};
use openui::{Act, Node, State, Value, code, lesson};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use unicode_width::UnicodeWidthStr;

use super::block::{Block, Does, Field, Hit, InForm, Row, clip, pad};
use super::{Exchange, Ui, charts, diagram};
use crate::app::markdown::{
    self, FRAME, INLINE_CODE, highlight, highlight_alone, spans_width, wrap, wrap_hard,
};
use crate::syntax;

pub(super) const DIM: Style = Style::new().fg(Color::DarkGray);
pub(super) const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
const ACCENT: Style = Style::new().fg(Color::Cyan);
/// A component inside more others than this isn't drawn.
const DEEPEST: usize = 32;
/// About how many of a page's pixels a column stands for, for the widths a document gives.
const PX: f64 = 8.0;

/// The colour of a tone or a variant; `None` for a neutral one.
pub(super) fn tone(name: &str) -> Option<Color> {
    Some(match name {
        "accent" | "info" | "primary" | "active" => Color::Cyan,
        "success" | "good" | "done" => Color::Green,
        "warning" => Color::Yellow,
        "danger" | "bad" | "blocked" => Color::Red,
        "violet" => Color::Magenta,
        _ => return None,
    })
}

pub(super) fn toned(name: &str) -> Style {
    Style::new().fg(tone(name).unwrap_or(Color::DarkGray))
}

/// Text a terminal can show: tabs as spaces, without control characters.
pub(super) fn plain(s: &str) -> String {
    s.replace('\t', "    ")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// Inline markdown as spans over `base`.
pub(super) fn rich(s: &str, base: Style) -> Row {
    let mut out = Row::new();
    for span in t::inline(s) {
        let mut style = base;
        if span.code {
            style = style.patch(INLINE_CODE);
        }
        if span.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        if span.italic {
            style = style.add_modifier(Modifier::ITALIC);
        }
        let text = plain(&span.text.replace('\n', " "));
        match span.link {
            Some(url) => {
                let named = url.strip_prefix("mailto:").unwrap_or(&url) != text;
                let link = style.fg(Color::Blue).add_modifier(Modifier::UNDERLINED);
                out.push(Span::styled(text, link));
                if named {
                    out.push(Span::styled(format!(" ({})", plain(&url)), DIM));
                }
            }
            None => out.push(Span::styled(text, style)),
        }
    }
    out
}

/// Inline markdown, wrapped.
pub(super) fn para(s: &str, width: usize, base: Style) -> Block {
    let mut rows = Vec::new();
    for line in s.trim_end().split('\n') {
        rows.extend(wrap(&rich(line, base), width.max(1)));
    }
    Block::of(rows)
}

/// Block markdown, as the chat draws it.
pub(super) fn prose(md: &str, width: usize) -> Block {
    let md = t::unescaped(md);
    let mut lines = Vec::new();
    markdown::render(&md, width.min(u16::MAX as usize) as u16, false, &mut lines);
    Block::of(
        lines
            .into_iter()
            .map(|l| {
                l.spans
                    .into_iter()
                    .map(|s| Span::styled(s.content.into_owned(), s.style))
                    .collect()
            })
            .collect(),
    )
}

fn pill(text: &str, variant: &str) -> Row {
    let style = match tone(variant) {
        Some(color) => Style::new().bg(color).fg(Color::Black),
        None => Style::new().bg(Color::DarkGray).fg(Color::White),
    };
    vec![Span::styled(format!(" {} ", plain(text)), style)]
}

/// `left`, wrapped, with `right` at the end of its first row.
fn with_right(left: Row, right: Row, width: usize) -> Block {
    let room = spans_width(&right);
    if room == 0 {
        return Block::of(wrap(&left, width));
    }
    if room + 8 > width {
        let mut rows = wrap(&left, width);
        rows.extend(wrap(&right, width));
        return Block::of(rows);
    }
    let mut rows = wrap(&left, width - room - 2);
    pad(&mut rows[0], width - room);
    rows[0].extend(right);
    Block::of(rows)
}

fn bar(filled: f64, width: usize, style: Style) -> Row {
    let on = (filled.clamp(0.0, 1.0) * width as f64).round() as usize;
    vec![
        Span::styled("█".repeat(on), style),
        Span::styled("░".repeat(width - on), DIM),
    ]
}

/// What's being drawn.
pub(super) struct Draw<'a> {
    pub state: &'a State,
    pub ui: &'a Ui,
    /// In the viewer, where controls work; in the chat they're only shown.
    pub live: bool,
    pub title: &'a str,
    pub talk: &'a [Exchange],
}

/// Where in the document a part is: its path, the form it's in and how deep.
#[derive(Clone)]
pub(super) struct At {
    path: String,
    form: Option<InForm>,
    depth: usize,
}

impl At {
    pub fn root() -> Self {
        Self {
            path: String::new(),
            form: None,
            depth: 0,
        }
    }

    fn to(&self, name: impl std::fmt::Display) -> Self {
        Self {
            path: format!("{}/{name}", self.path),
            form: self.form.clone(),
            depth: self.depth + 1,
        }
    }

    fn key(&self, name: impl std::fmt::Display) -> String {
        format!("{}/{name}", self.path)
    }
}

/// The values to draw in `v`, lists of them laid out flat.
fn flat(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(items) => items.iter().flat_map(flat).collect(),
        Value::Null | Value::Action(_) | Value::Object(_) => Vec::new(),
        other => vec![other.clone()],
    }
}

fn name_of(v: &Value) -> &str {
    match v {
        Value::Node(n) => &n.name,
        _ => "TextContent",
    }
}

impl Draw<'_> {
    fn place(&self, key: &str) -> Option<usize> {
        self.ui.places.get(key).copied()
    }

    /// Values one under another.
    fn column(&self, v: &Value, width: usize, at: &At, gap: usize) -> Block {
        self.items(&flat(v), width, at, gap)
    }

    fn items(&self, items: &[Value], width: usize, at: &At, gap: usize) -> Block {
        let mut out = Block::default();
        let mut before = String::new();
        for (i, item) in items.iter().enumerate() {
            let name = name_of(item);
            // A label stays with what it's for, and figures of a kind with each other.
            let tight = before == "InlineHeader" || (before == name && name == "Progress");
            let block = self.value(item, width, &at.to(i));
            if !block.is_empty() {
                out.stack(block, if tight { 0 } else { gap });
                before = name.to_string();
            }
        }
        out
    }

    fn value(&self, v: &Value, width: usize, at: &At) -> Block {
        match v {
            Value::Node(n) => self.node(n, width, at),
            Value::Array(_) => self.column(v, width, at, 1),
            Value::Null | Value::Action(_) | Value::Object(_) => Block::default(),
            other => para(&other.text(), width, Style::new()),
        }
    }

    /// Content that may be text, a component or several.
    fn content(&self, v: &Value, width: usize, at: &At) -> Block {
        match v {
            Value::Str(s) => text(s, width, Style::new()),
            other => self.value(other, width, at),
        }
    }

    /// Values in columns as wide as each other, at least `min` wide.
    fn grid(&self, items: &[Value], min: usize, width: usize, at: &At) -> Block {
        const GAP: usize = 2;
        let fit = ((width + GAP) / (min + GAP)).clamp(1, items.len().max(1));
        // Never one left over under a full row, when one column fewer shares them out.
        let cols = match items.len() % fit {
            1 if fit > 2 => fit - 1,
            _ => fit,
        };
        let each = (width.saturating_sub(GAP * (cols - 1)) / cols).max(1);
        let mut out = Block::default();
        for (r, row) in items.chunks(cols).enumerate() {
            let blocks = row
                .iter()
                .enumerate()
                .map(|(i, v)| (self.value(v, each, &at.to(r * cols + i)), each))
                .collect();
            out.stack(Block::beside(blocks, GAP), 1);
        }
        out
    }

    fn row(&self, n: &Node, width: usize, at: &At) -> Block {
        let items = flat(n.arg("children"));
        let blocks: Vec<Block> = items
            .iter()
            .enumerate()
            .map(|(i, v)| self.value(v, width, &at.to(i)))
            .collect();
        let widths: Vec<usize> = blocks.iter().map(Block::width).collect();
        let gap = 2;
        let total: usize = widths.iter().sum::<usize>() + gap * items.len().saturating_sub(1);
        if total <= width {
            let spare = match items.len() {
                n_items if n_items > 1 && n.str("align") == "between" => {
                    (width - total) / (n_items - 1)
                }
                _ => 0,
            };
            return Block::beside(blocks.into_iter().zip(widths).collect(), gap + spare);
        }
        // Small things go on to the next line; wide ones share it out.
        if widths.iter().all(|w| *w <= width / 2) {
            return Block::flow(blocks, width, gap, 1);
        }
        self.grid(&items, 28, width, at)
    }

    pub fn node(&self, n: &Node, width: usize, at: &At) -> Block {
        let w = width.max(1);
        if at.depth > DEEPEST {
            return Block::of(vec![vec![Span::styled("…", DIM)]]);
        }
        match n.name.as_str() {
            // -------------------------------------------------------- layout
            "Stack" if n.str("direction") == "row" => self.row(n, w, at),
            "Stack" => {
                let gap = (n.str("gap") != "s") as usize;
                self.column(n.arg("children"), w, at, gap)
            }
            "Grid" => {
                let items = flat(n.arg("children"));
                let metrics = items.iter().all(|i| name_of(i) == "Metric");
                let min = match n.arg("minWidth").num() {
                    _ if metrics => 16,
                    px if px >= 80.0 => (px.min(480.0) / PX) as usize,
                    _ => 27,
                };
                self.grid(&items, min, w, at)
            }
            "Card" => self.card(n, w, at),
            "CardHeader" => {
                let mut out = para(&n.str("title"), w, BOLD);
                if let Some(s) = n.opt("subtitle") {
                    out.append(para(&s, w, DIM));
                }
                out
            }
            "InlineHeader" => {
                let mut out = para(&n.str("title"), w, ACCENT.add_modifier(Modifier::BOLD));
                if let Some(s) = n.opt("description") {
                    out.append(para(&s, w, DIM));
                }
                out
            }
            "Separator" => Block::of(vec![vec![Span::styled("─".repeat(w), FRAME)]]),
            "Tabs" => self.tabs(n, w, at),
            "Accordion" => {
                let mut out = Block::default();
                for (i, item) in nodes(n.arg("items"), "AccordionItem").iter().enumerate() {
                    out.append(self.section(item, w, &at.to(i)));
                }
                out
            }
            // On its own, as an item outside its list sometimes is.
            "AccordionItem" => self.section(n, w, at),
            "Steps" if self.live && n.str("mode") == "walk" => self.walk(n, w, at),
            "Steps" => self.steps(n, w, at),
            // -------------------------------------------------------- content
            "TextContent" => {
                let style = match n.str("size").as_str() {
                    "small" => DIM,
                    "large" | "large-heavy" => BOLD,
                    _ => Style::new(),
                };
                text(&n.str("text"), w, style)
            }
            "Markdown" => prose(&n.str("text"), w),
            "Callout" => {
                let style = toned(&n.opt("variant").unwrap_or_else(|| "info".into()));
                let inner = w.saturating_sub(2);
                let mut out = para(&n.str("title"), inner, style.add_modifier(Modifier::BOLD));
                if let Some(d) = n.opt("description") {
                    out.append(text(&d, inner, Style::new()));
                }
                out.indent(Span::styled("▌ ", style), Span::styled("▌ ", style))
            }
            "CodeBlock" => self.code(n, w, at),
            "Diff" => diff(n, w),
            "Table" => self.table(n, w, at),
            "Metric" => {
                let mut value = vec![Span::styled(plain(&figure(n.arg("value"))), BOLD)];
                if let Some(d) = n.opt("delta") {
                    value.push(Span::raw("  "));
                    value.push(Span::styled(plain(&d), toned(&n.str("tone"))));
                }
                let mut out = Block::of(wrap(&value, w));
                out.append(para(&n.str("label"), w, DIM));
                out
            }
            "Progress" => {
                let max = match n.arg("max").num() {
                    m if m > 0.0 => m,
                    _ => 100.0,
                };
                let value = n.arg("value").num();
                let text = format!(
                    "{} / {}",
                    openui::eval::num_text(value),
                    openui::eval::num_text(max)
                );
                let style = toned(&n.opt("tone").unwrap_or_else(|| "accent".into()));
                let label = rich(&n.str("label"), Style::new());
                let mut out = with_right(label, vec![Span::styled(text, DIM)], w);
                out.push(bar(value / max, w, style));
                out
            }
            "Tag" => Block::of(vec![clip(pill(&n.str("text"), &n.str("variant")), w)]),
            "TagBlock" => {
                let tags = flat(n.arg("tags"))
                    .iter()
                    .map(|v| match v {
                        Value::Node(tag) => self.node(tag, w, at),
                        other => Block::of(vec![clip(pill(&other.text(), ""), w)]),
                    })
                    .collect();
                Block::flow(tags, w, 1, 0)
            }
            "ListBlock" => {
                let variant = n.str("variant");
                let items = flat(n.arg("items"));
                let digits = items.len().to_string().len();
                let mut out = Block::default();
                for (i, item) in items.iter().enumerate() {
                    let marker = match variant.as_str() {
                        "number" => Span::styled(format!("{:>digits$}. ", i + 1), ACCENT),
                        "plain" => Span::raw(""),
                        "pros" => Span::styled("+ ", toned("good")),
                        "cons" => Span::styled("− ", toned("bad")),
                        "check" => Span::styled("✓ ", toned("good")),
                        _ => Span::styled("• ", ACCENT),
                    };
                    let room = marker.content.width();
                    let rest = Span::raw(" ".repeat(room));
                    let inner = w.saturating_sub(room).max(1);
                    let body = match item {
                        Value::Node(li) => self.node(li, inner, &at.to(i)),
                        other => para(&other.text(), inner, Style::new()),
                    };
                    out.append(body.indent(marker, rest));
                }
                out
            }
            "ListItem" => {
                let acts = actions(n.arg("action"));
                let title = if acts.is_empty() {
                    Style::new()
                } else {
                    Style::new().fg(Color::Blue)
                };
                let meta = n
                    .opt("meta")
                    .map(|m| vec![Span::styled(plain(&m), DIM)])
                    .unwrap_or_default();
                let mut out = with_right(rich(&n.str("title"), title), meta, w);
                if let Some(s) = n.opt("subtitle") {
                    out.append(para(&s, w, DIM));
                }
                if acts.is_empty() {
                    out
                } else {
                    out.hit(&at.path, Does::Run(acts, None))
                }
            }
            "Tree" => {
                let mut out = Block::default();
                for (i, item) in nodes(n.arg("items"), "TreeItem").iter().enumerate() {
                    out.append(self.tree(item, w, &at.to(i)));
                }
                out
            }
            "TreeItem" => self.tree(n, w, at),
            "Flow" => diagram::flow(
                &nodes(n.arg("nodes"), "FlowNode"),
                n.str("direction") == "column",
                w,
            ),
            "FlowNode" => diagram::flow(std::slice::from_ref(n), true, w),
            "Diagram" => diagram::diagram(n, w),
            "Sequence" => diagram::sequence(n, w),
            "Image" | "Video" => self.media(n, w, at),
            "PullRequest" => self.pull_request(n, w, at),
            // -------------------------------------------------------- charts
            "BarChart" | "HorizontalBarChart" | "LineChart" | "AreaChart" | "PieChart" => {
                let picked = self.place(&at.path).filter(|p| *p > 0).map(|p| p - 1);
                let (block, points) = charts::chart(n, w, picked);
                if points == 0 || !self.live {
                    return block;
                }
                let to = |p: usize| Does::Place(at.path.clone(), p + 1);
                block.hit_sides(
                    &at.path,
                    Does::Place(at.path.clone(), 0),
                    to(picked.map_or(points - 1, |p| (p + points - 1) % points)),
                    to(picked.map_or(0, |p| (p + 1) % points)),
                )
            }
            // -------------------------------------------------------- interactive
            "Button" => {
                let acts = actions(n.arg("action"));
                let label: String = rich(&n.str("label"), Style::new())
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect();
                let style = match n.str("variant").as_str() {
                    _ if acts.is_empty() => DIM,
                    "primary" => ACCENT.add_modifier(Modifier::BOLD),
                    "danger" => toned("danger").add_modifier(Modifier::BOLD),
                    "ghost" => Style::new(),
                    _ => BOLD,
                };
                let button = self.button(&label, style, w);
                if acts.is_empty() {
                    button
                } else {
                    button.hit(&at.path, Does::Run(acts, at.form.clone()))
                }
            }
            "Buttons" if n.str("direction") == "column" => self.column(n.arg("items"), w, at, 0),
            "Buttons" => {
                let buttons = flat(n.arg("items"))
                    .iter()
                    .enumerate()
                    .map(|(i, b)| self.value(b, w, &at.to(i)))
                    .collect();
                Block::flow(buttons, w, 1, 0)
            }
            "FollowUpBlock" => self.column(n.arg("items"), w, at, 0),
            "FollowUpItem" => {
                let text = n.str("text");
                let blue = Style::new().fg(Color::Blue);
                para(&text, w.saturating_sub(2), blue)
                    .indent(Span::styled("→ ", ACCENT), Span::raw("  "))
                    .hit(&at.path, Does::Run(actions(&Value::Str(text)), None))
            }
            "Form" => {
                let mut inside = at.to("form");
                inside.form = Some(InForm {
                    info: Rc::new(FormInfo::read(n)),
                    tried: at.key("tried"),
                });
                let mut out = self.column(n.arg("fields"), w, &inside.to("f"), 1);
                out.stack(self.value(n.arg("buttons"), w, &inside.to("b")), 1);
                out
            }
            "FormControl" => {
                let mut out = para(&n.str("label"), w, BOLD);
                let control = n.arg("control");
                out.append(self.value(control, w, &at.to("c")));
                if let Some(h) = n.opt("hint") {
                    out.append(para(&h, w, DIM));
                }
                let tried = at
                    .form
                    .as_ref()
                    .is_some_and(|f| self.place(&f.tried) == Some(1));
                if let Value::Node(c) = control
                    && tried
                    && let Some(wrong) = validate(&self.get(&var_of(c)), c.arg("rules"))
                {
                    out.append(para(&wrong, w, toned("bad")));
                }
                out
            }
            "Input" | "TextArea" | "Select" | "Switch" | "Slider" | "SegmentedControl" => {
                self.control(n, w, at)
            }
            // -------------------------------------------------------- lessons
            "Lesson" => self.lesson(n, w, at),
            // Parts of something else, drawn by it; and components tamale doesn't have.
            _ => Block::default(),
        }
    }

    fn get(&self, var: &str) -> Value {
        self.state.get(var).cloned().unwrap_or_default()
    }

    fn button(&self, label: &str, style: Style, width: usize) -> Block {
        let row = vec![
            Span::styled("[ ", DIM),
            Span::styled(plain(label), style),
            Span::styled(" ]", DIM),
        ];
        Block::of(wrap(&row, width))
    }

    fn card(&self, n: &Node, width: usize, at: &At) -> Block {
        if width < 16 {
            return self.column(n.arg("children"), width, at, 1);
        }
        let style = toned(&n.str("variant"));
        let inner = width - 4;
        let mut items = flat(n.arg("children"));
        // A headline that fits goes in the frame.
        let mut title = None;
        let mut under = Block::default();
        if let Some(Value::Node(h)) = items.first()
            && h.name == "CardHeader"
        {
            let row = rich(&h.str("title"), BOLD);
            if !row.is_empty() && spans_width(&row) + 6 <= width {
                if let Some(s) = h.opt("subtitle") {
                    under = para(&s, inner, DIM);
                }
                title = Some(row);
                items[0] = Value::Null;
            }
        }
        let mut body = under;
        body.stack(self.items(&items, inner, at, 1), 1);
        if body.is_empty() && title.is_none() {
            return body;
        }
        body.frame(width, style, title)
    }

    fn tabs(&self, n: &Node, width: usize, at: &At) -> Block {
        let items = nodes(n.arg("items"), "TabItem");
        let count = items.len();
        if count == 0 {
            return Block::default();
        }
        let current = self.place(&at.path).unwrap_or(0).min(count - 1);
        let labels = items.iter().map(|i| i.str("trigger")).collect::<Vec<_>>();
        let mut out = self.choices(&at.path, &labels, Some(current), width, |i| {
            Does::Place(at.path.clone(), i)
        });
        out.push(vec![Span::styled("─".repeat(width), FRAME)]);
        out.append(self.content(items[current].arg("content"), width, &at.to(current)));
        out
    }

    /// Labels in a row, one of them picked: one stop for the keyboard, where ← and → pick.
    fn choices(
        &self,
        key: &str,
        labels: &[String],
        current: Option<usize>,
        width: usize,
        pick: impl Fn(usize) -> Does,
    ) -> Block {
        let count = labels.len();
        let blocks = labels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                let on = current == Some(i);
                let style = if on {
                    ACCENT.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                } else {
                    Style::new().fg(Color::Gray)
                };
                let mut b = para(label, width, style).hit(key, pick(i));
                if let Some(hit) = b.hits.last_mut() {
                    hit.stop = on || (current.is_none() && i == 0);
                    hit.sides = Some(Box::new((
                        pick(current.map_or(0, |c| (c + count - 1) % count)),
                        pick(current.map_or(0, |c| (c + 1) % count)),
                    )));
                }
                b
            })
            .collect();
        Block::flow(blocks, width, 3, 0)
    }

    /// A line that opens what's under it.
    fn section(&self, n: &Node, width: usize, at: &At) -> Block {
        let open = self
            .place(&at.path)
            .map_or(n.arg("open").truthy(), |p| p == 1);
        let mut out = self.opens(&n.str("trigger"), BOLD, open, width, &at.path);
        if open {
            let inner = width.saturating_sub(2).max(1);
            let pad = Span::raw("  ");
            out.append(
                self.content(n.arg("content"), inner, &at.to("in"))
                    .indent(pad.clone(), pad),
            );
        }
        out
    }

    fn opens(&self, label: &str, style: Style, open: bool, width: usize, key: &str) -> Block {
        para(label, width.saturating_sub(2), style)
            .indent(
                Span::styled(if open { "▾ " } else { "▸ " }, DIM),
                Span::raw("  "),
            )
            .hit(key, Does::Place(key.to_string(), !open as usize))
    }

    fn tree(&self, n: &Node, width: usize, at: &At) -> Block {
        let children = nodes(n.arg("children"), "TreeItem");
        let detail = n.arg("detail");
        let label = n.str("label");
        if children.is_empty() && detail.is_null() {
            return para(&label, width.saturating_sub(2), Style::new())
                .indent(Span::raw("  "), Span::raw("  "));
        }
        let open = self
            .place(&at.path)
            .map_or(n.arg("open").truthy(), |p| p == 1);
        // The chat can't open one, so there every branch is shown, and only details wait.
        let branches = open || !self.live;
        let mut out = self.opens(
            &label,
            Style::new(),
            if children.is_empty() { open } else { branches },
            width,
            &at.path,
        );
        let inner = width.saturating_sub(2).max(1);
        let guide = Span::styled("│ ", FRAME);
        if open && !detail.is_null() {
            let detail = match detail {
                Value::Str(s) => text(s, inner, DIM),
                other => self.value(other, inner, &at.to("d")),
            };
            out.append(detail.indent(guide.clone(), guide.clone()));
        }
        if branches {
            for (i, child) in children.iter().enumerate() {
                out.append(
                    self.tree(child, inner, &at.to(i))
                        .indent(guide.clone(), guide.clone()),
                );
            }
        }
        out
    }

    fn steps(&self, n: &Node, width: usize, at: &At) -> Block {
        let items = nodes(n.arg("items"), "StepsItem");
        let room = items.len().to_string().len() + 1;
        let inner = width.saturating_sub(room).max(1);
        let mut out = Block::default();
        for (i, item) in items.iter().enumerate() {
            let status = item.str("status");
            let marker = match status.as_str() {
                "done" => "✓".to_string(),
                _ => (i + 1).to_string(),
            };
            let style = match tone(&status) {
                Some(color) => Style::new().fg(color),
                None => ACCENT,
            };
            let tag = match status.as_str() {
                "" => Row::new(),
                s => vec![Span::styled(plain(s), toned(s))],
            };
            let mut step = with_right(rich(&item.str("title"), BOLD), tag, inner);
            step.append(self.content(item.arg("details"), inner, &at.to(i)));
            let rail = if i + 1 < items.len() { "│" } else { "" };
            out.append(step.indent(
                Span::styled(format!("{marker:<room$}"), style),
                Span::styled(format!("{rail:<room$}"), FRAME),
            ));
        }
        out
    }

    /// Steps one at a time.
    fn walk(&self, n: &Node, width: usize, at: &At) -> Block {
        let items = nodes(n.arg("items"), "StepsItem");
        let count = items.len();
        if count == 0 {
            return Block::default();
        }
        let current = self.place(&at.path).unwrap_or(0).min(count - 1);
        let to = |i: usize| Does::Place(at.path.clone(), i);
        let (back, next) = (current.saturating_sub(1), (current + 1).min(count - 1));
        let mut out = Block::of(vec![clip(
            vec![
                Span::styled("━".repeat(current + 1), ACCENT),
                Span::styled("━".repeat(count - current - 1), DIM),
                Span::styled(format!("  {} of {count}", current + 1), DIM),
            ],
            width,
        )]);
        out.append(para(&items[current].str("title"), width, BOLD));
        out.append(self.content(items[current].arg("details"), width, &at.to(current)));
        let style = |on: bool| if on { BOLD } else { DIM };
        let mut nav = Block::flow(
            vec![
                self.button("← Back", style(current > 0), width)
                    .hit(&at.path, to(back)),
                self.button("Next →", style(current + 1 < count), width)
                    .hit(&at.path, to(next)),
            ],
            width,
            1,
            0,
        );
        for (i, hit) in nav.hits.iter_mut().enumerate() {
            hit.stop = i == 1;
            hit.sides = Some(Box::new((to(back), to(next))));
        }
        out.append(nav);
        out
    }

    fn code(&self, n: &Node, width: usize, at: &At) -> Block {
        let source = n.str("code");
        let language = n.str("language");
        let filename = n.opt("filename");
        let marks = t::line_set(
            &n.arg("highlight")
                .items()
                .iter()
                .map(Value::text)
                .collect::<Vec<_>>(),
        );
        let start = match n.arg("startLine").num() {
            s if s >= 1.0 => s as usize,
            _ => 1,
        };
        // Markdown is written to be read drawn, unless it's its lines that are pointed at.
        let drawn = t::is_markdown(&language) && marks.is_empty() && start == 1;
        let name = filename.clone().unwrap_or_else(|| language.clone());
        let mut head = vec![Span::styled("╭─ ", FRAME), Span::styled(plain(&name), DIM)];
        if name.is_empty() {
            head.pop();
        }
        let copy = match self.live {
            true => Block::of(vec![vec![Span::styled("copy", DIM)]])
                .hit(&at.key("copy"), Does::Copy(source.clone())),
            false => Block::default(),
        };
        let mut out = Block::flow(vec![Block::of(vec![clip(head, width)]), copy], width, 2, 0);
        let bar = Span::styled("│ ", FRAME);
        let inner = width.saturating_sub(2).max(1);
        if drawn {
            out.append(prose(&source, inner).indent(bar.clone(), bar));
        } else {
            let shown: String = t::dedent(source.trim_matches('\n')).replace('\t', "    ");
            let lang = match &filename {
                Some(f) if syntax::for_language(&language).is_none() => code::language_of(f),
                _ => language,
            };
            let lines = highlight(&lang, &shown);
            let marked = |no: usize| marks.iter().any(|(a, b)| *a <= no && no <= *b);
            let any = (0..lines.len()).any(|i| marked(start + i));
            let digits = (start + lines.len()).to_string().len();
            let room = inner.saturating_sub(digits + 1).max(1);
            for (i, mut line) in lines.into_iter().enumerate() {
                let no = start + i;
                let on = marked(no);
                if any && !on {
                    for span in &mut line {
                        span.style = span.style.add_modifier(Modifier::DIM);
                    }
                }
                let edge = match on {
                    true => Span::styled("▌ ", toned("warning")),
                    false => bar.clone(),
                };
                let number = if on { toned("warning") } else { DIM };
                for (j, part) in wrap_hard(&line, room).into_iter().enumerate() {
                    let label = if j == 0 {
                        no.to_string()
                    } else {
                        String::new()
                    };
                    let mut row = vec![
                        edge.clone(),
                        Span::styled(format!("{label:>digits$} "), number),
                    ];
                    row.extend(part);
                    out.push(row);
                }
            }
        }
        out.push(vec![Span::styled("╰─", FRAME)]);
        out
    }

    fn cell(&self, v: &Value, ty: &str, width: usize, at: &At) -> Block {
        match (v, ty) {
            (Value::Null, _) => Block::default(),
            (Value::Node(n), _) => self.node(n, width, at),
            (v, "code") => Block::of(wrap(
                &[Span::styled(plain(&v.text()), INLINE_CODE)],
                width.max(1),
            )),
            (v, "tag") => Block::of(vec![clip(pill(&v.text(), ""), width)]),
            (v, "number") => para(&figure(v), width, Style::new()),
            (v, _) => para(&v.text(), width, Style::new()),
        }
    }

    fn table(&self, n: &Node, width: usize, at: &At) -> Block {
        const GAP: usize = 2;
        let cols = nodes(n.arg("columns"), "Col");
        if cols.is_empty() {
            return Block::default();
        }
        let data: Vec<Vec<Value>> = cols.iter().map(|c| c.arg("data").items()).collect();
        let types: Vec<String> = cols.iter().map(|c| c.str("type")).collect();
        let labels: Vec<String> = cols.iter().map(|c| c.str("label")).collect();
        let count = data.iter().map(Vec::len).max().unwrap_or(0);
        let null = Value::Null;
        let value = |r: usize, c: usize| data[c].get(r).unwrap_or(&null);
        let cell_at = |r: usize, c: usize| at.to(format!("{r}.{c}"));
        let mut widths: Vec<usize> = (0..cols.len())
            .map(|c| {
                (0..count)
                    .map(|r| match value(r, c) {
                        // A component takes what it's given, so it's given a little.
                        v @ Value::Node(_) => self.cell(v, "", 24, &cell_at(r, c)).width(),
                        v => self.cell(v, &types[c], 4000, &cell_at(r, c)).width(),
                    })
                    .chain([spans_width(&rich(&labels[c], BOLD))])
                    .max()
                    .unwrap_or(0)
                    .max(1)
            })
            .collect();
        let gaps = GAP * (cols.len() - 1);
        let least: usize = widths.iter().map(|w| (*w).min(8)).sum();
        let mut out = Block::default();
        if least + gaps > width {
            // Too narrow for columns: each row a list of its own, named by its first cell.
            for r in 0..count {
                let mut card = Block::default();
                for (c, label) in labels.iter().enumerate() {
                    if value(r, c).is_null() {
                        continue;
                    }
                    if c > 0 {
                        card.append(para(label, width, DIM));
                    }
                    card.append(self.cell(value(r, c), &types[c], width, &cell_at(r, c)));
                }
                out.stack(card, 1);
            }
        } else {
            while widths.iter().sum::<usize>() + gaps > width {
                let widest = (0..cols.len()).max_by_key(|&i| widths[i]).unwrap_or(0);
                widths[widest] -= 1;
            }
            let line = |cells: Vec<Block>| {
                let cells = cells
                    .into_iter()
                    .enumerate()
                    .map(|(c, b)| {
                        let spare = widths[c].saturating_sub(b.width());
                        let b = if types[c] == "number" && spare > 0 {
                            let pad = Span::raw(" ".repeat(spare));
                            b.indent(pad.clone(), pad)
                        } else {
                            b
                        };
                        (b, widths[c])
                    })
                    .collect();
                Block::beside(cells, GAP)
            };
            out.append(line(
                labels
                    .iter()
                    .zip(&widths)
                    .map(|(l, w)| para(l, *w, BOLD))
                    .collect(),
            ));
            let rule = || {
                vec![Span::styled(
                    "─".repeat(widths.iter().sum::<usize>() + gaps),
                    FRAME,
                )]
            };
            out.push(rule());
            let rows: Vec<Block> = (0..count)
                .map(|r| {
                    line(
                        (0..cols.len())
                            .map(|c| self.cell(value(r, c), &types[c], widths[c], &cell_at(r, c)))
                            .collect(),
                    )
                })
                .collect();
            // Rows that wrapped need telling apart.
            let apart = rows.iter().any(|b| b.rows.len() > 1);
            for (r, row) in rows.into_iter().enumerate() {
                if apart && r > 0 {
                    out.push(rule());
                }
                out.append(row);
            }
        }
        if let Some(caption) = n.opt("caption") {
            out.append(para(&caption, width, DIM));
        }
        out
    }

    fn media(&self, n: &Node, width: usize, at: &At) -> Block {
        let src = n.str("src").trim().to_string();
        let video = n.name == "Video";
        let what = if video { "▶ " } else { "▣ " };
        let inner = width.saturating_sub(2).max(1);
        let name = src.rsplit('/').next().unwrap_or_default().to_string();
        let mut out = Block::default();
        if let Some(alt) = n.opt("alt") {
            out.append(para(&alt, inner, Style::new()));
        }
        if src.starts_with("data:") {
            out.append(para("A picture in the document itself", inner, DIM));
        } else {
            let shown = if self.live { &src } else { &name };
            let blue = Style::new().fg(Color::Blue);
            out.append(Block::of(wrap(&[Span::styled(plain(shown), blue)], inner)));
        }
        out = out.indent(Span::styled(what, ACCENT), Span::raw("  "));
        if src.starts_with("https://") {
            out = out.hit(&at.path, Does::Run(vec![Act::OpenUrl(src)], None));
        } else if !src.contains(':') {
            out = out.hit(&at.path, Does::OpenFile(src));
        }
        if let Some(caption) = n.opt("caption") {
            let pad = Span::raw("  ");
            out.append(para(&caption, inner, DIM).indent(pad.clone(), pad));
        }
        out
    }

    fn pull_request(&self, n: &Node, width: usize, at: &At) -> Block {
        use openui::pr;
        let title = n.str("title").trim().to_string();
        let body = t::unescaped(&n.str("body")).into_owned();
        let given = |name: &str| n.opt(name).map(|v| v.trim().to_string());
        let (base, head) = (given("base"), given("head"));
        let repo = given("repo").filter(|r| pr::is_repo(r));
        let draft = n.arg("draft").truthy();
        let mut out = Block::default();
        let credits = pr::credits(&format!("{title}\n{body}"));
        let warn = |title: &str, lines: &str, style: Style| {
            let mut b = para(
                title,
                width.saturating_sub(2),
                style.add_modifier(Modifier::BOLD),
            );
            b.append(Block::of(
                lines
                    .lines()
                    .flat_map(|l| wrap(&[Span::raw(plain(l))], width.saturating_sub(2).max(1)))
                    .collect(),
            ));
            b.indent(Span::styled("▌ ", style), Span::styled("▌ ", style))
        };
        if !credits.is_empty() {
            let lines = credits.join("\n");
            out.stack(warn("This text credits a tool", &lines, toned("bad")), 1);
        }
        let mut told: Vec<String> = Vec::new();
        for text in code_free(&body) {
            for piece in pr::pieces(&text) {
                if let pr::Piece::Mention(who) = piece {
                    let who = format!("@{who}");
                    if !told.contains(&who) {
                        told.push(who);
                    }
                }
            }
        }
        if !told.is_empty() {
            let title = format!("Opening this notifies {}", told.join(", "));
            let why = "GitHub tells everyone a description mentions.";
            out.stack(warn(&title, why, toned("warning")), 1);
        }
        let inner = width.saturating_sub(4).max(1);
        let who =
            given("author").map_or("You".to_string(), |a| a.trim_start_matches('@').to_string());
        let commits = match n.arg("commits").num() {
            1.0 => " 1 commit".to_string(),
            c if c > 1.0 => format!(" {} commits", c as u64),
            _ => String::new(),
        };
        let mut view = para(
            if title.is_empty() { "No title" } else { &title },
            inner,
            BOLD,
        );
        let mut meta = match draft {
            true => pill("Draft", ""),
            false => pill("Open", "success"),
        };
        meta.push(Span::styled(format!(" {who} wants to merge{commits}"), DIM));
        for (word, branch) in [(" into ", &base), (" from ", &head)] {
            if let Some(branch) = branch {
                meta.push(Span::styled(word, DIM));
                meta.push(Span::styled(plain(branch), INLINE_CODE));
            }
        }
        view.append(Block::of(wrap(&meta, inner)));
        view.stack(
            if body.trim().is_empty() {
                para("No description provided.", inner, DIM)
            } else {
                prose(&body, inner)
            },
            1,
        );
        let name = repo.as_deref().map(|r| vec![Span::styled(plain(r), DIM)]);
        let name = name.filter(|r| spans_width(r) + 6 <= width);
        out.stack(view.frame(width.max(4), FRAME, name), 1);
        if self.live {
            let mut buttons = vec![
                self.button("Copy title", BOLD, width)
                    .hit(&at.key("title"), Does::Copy(title.clone())),
                self.button("Copy description", BOLD, width)
                    .hit(&at.key("body"), Does::Copy(body.clone())),
            ];
            let form = repo.as_deref().and_then(|r| {
                let (base, head) = (base.unwrap_or_default(), head.unwrap_or_default());
                pr::form_url(r, &base, &head, &title, &body)
            });
            if let Some(url) = form {
                buttons.push(
                    self.button("Open GitHub's form ↗", Style::new(), width)
                        .hit(&at.key("form"), Does::Run(vec![Act::OpenUrl(url)], None)),
                );
            }
            out.append(Block::flow(buttons, width, 1, 0));
        }
        out
    }

    /// A box for text: what's in it, or what it's for, and the cursor while it's typed in.
    fn field(
        &self,
        key: &str,
        text: String,
        hint: &str,
        rows: usize,
        width: usize,
        field: Field,
    ) -> Block {
        let lines = rows > 1;
        let width = width.clamp(4, 72);
        let inner = width - 4;
        let editing = self.ui.editing.as_ref().filter(|e| e.key == key);
        let shown = editing.map_or(text.as_str(), |e| e.text.as_str());
        let mut body: Vec<Row> = Vec::new();
        if let Some(e) = editing {
            // The cursor is a character of its own, lit.
            let (before, after) = e.text.split_at(e.cursor);
            let mut rest = after.chars();
            let on = rest.next();
            let lit = Style::new().add_modifier(Modifier::REVERSED);
            let mut line = Row::new();
            for (i, part) in before.split('\n').enumerate() {
                if i > 0 {
                    body.extend(wrap_hard(&std::mem::take(&mut line), inner.max(1)));
                }
                line.push(Span::raw(plain(part)));
            }
            let tail = match on {
                None | Some('\n') => {
                    line.push(Span::styled(" ", lit));
                    after
                }
                Some(c) => {
                    line.push(Span::styled(plain(&c.to_string()), lit));
                    rest.as_str()
                }
            };
            for (i, part) in tail.split('\n').enumerate() {
                if i > 0 {
                    body.extend(wrap_hard(&std::mem::take(&mut line), inner.max(1)));
                }
                line.push(Span::raw(plain(part)));
            }
            body.extend(wrap_hard(&line, inner.max(1)));
        } else if shown.is_empty() {
            body = wrap(&[Span::styled(plain(hint), DIM)], inner.max(1));
        } else {
            for line in shown.split('\n') {
                body.extend(wrap_hard(&[Span::raw(plain(line))], inner.max(1)));
            }
        }
        body.resize(body.len().max(rows.min(8)), Row::new());
        let style = if editing.is_some() { ACCENT } else { DIM };
        let mut out = Block::of(body)
            .frame(width, style, None)
            .hit(key, Does::Edit { field, text, lines });
        if let Some(hit) = out.hits.last_mut() {
            hit.fill = false;
        }
        out
    }

    fn control(&self, n: &Node, width: usize, at: &At) -> Block {
        let var = var_of(n);
        let value = self.get(&var);
        let key = &at.path;
        let write = |v: Value| Does::Write(var.clone(), v);
        match n.name.as_str() {
            "Select" | "SegmentedControl" => {
                let items = nodes(n.arg("items"), "SelectItem");
                let current = items.iter().position(|i| i.str("value") == value.text());
                let current = current.filter(|_| !value.is_null());
                let labels: Vec<String> = items.iter().map(|i| i.str("label")).collect();
                let pick = |i: usize| match items.get(i) {
                    Some(item) => write(Value::Str(item.str("value"))),
                    None => Does::Nothing,
                };
                if n.name == "SegmentedControl" {
                    return self.choices(key, &labels, current, width, pick);
                }
                let open = self.place(key) == Some(1);
                let shown = match current {
                    Some(i) => rich(&labels[i], Style::new()),
                    None => {
                        let hint = n.opt("placeholder").unwrap_or_else(|| "Choose…".into());
                        vec![Span::styled(plain(&hint), DIM)]
                    }
                };
                let count = items.len().max(1);
                let mut row = vec![Span::styled("[ ", DIM)];
                row.extend(shown);
                row.push(Span::styled(if open { " ▴ ]" } else { " ▾ ]" }, DIM));
                let mut out = Block::of(wrap(&row, width)).hit_sides(
                    key,
                    Does::Place(key.clone(), !open as usize),
                    pick(current.map_or(0, |c| (c + count - 1) % count)),
                    pick(current.map_or(0, |c| (c + 1) % count)),
                );
                if let Some(hit) = out.hits.last_mut() {
                    hit.fill = true;
                }
                if open {
                    for (i, label) in labels.iter().enumerate() {
                        let on = current == Some(i);
                        let does = Does::Many(vec![pick(i), Does::Place(key.clone(), 0)]);
                        let style = if on { ACCENT } else { Style::new() };
                        out.append(
                            para(label, width.saturating_sub(4), style)
                                .indent(
                                    Span::styled(if on { "  ● " } else { "  ○ " }, style),
                                    Span::raw("    "),
                                )
                                .hit(&at.key(format!("o{i}")), does),
                        );
                    }
                }
                out
            }
            "Switch" => {
                let on = value.truthy();
                let (mark, style) = match on {
                    true => ("[x] ", toned("good")),
                    false => ("[ ] ", DIM),
                };
                para(&n.str("label"), width.saturating_sub(4), Style::new())
                    .indent(Span::styled(mark, style), Span::raw("    "))
                    .hit(key, write(Value::Bool(!on)))
            }
            "Slider" => {
                let (min, max) = (n.arg("min").num(), n.arg("max").num());
                let max = max.max(min);
                let step = match n.arg("step").num() {
                    s if s > 0.0 => s,
                    _ => 1.0,
                };
                let v = if value.is_null() { min } else { value.num() };
                let to = |v: f64| {
                    // On the steps, without what adding fractions leaves behind.
                    let v = min + ((v - min) / step).round() * step;
                    write(Value::Num((v.clamp(min, max) * 1e9).round() / 1e9))
                };
                let track = 24.min(width.max(2));
                let share = if max > min {
                    (v - min) / (max - min)
                } else {
                    0.0
                };
                let on = (share.clamp(0.0, 1.0) * (track - 1) as f64).round() as usize;
                let mut row = match n.opt("label") {
                    Some(l) => rich(&format!("{l}  "), Style::new()),
                    None => Row::new(),
                };
                row.push(Span::styled("━".repeat(on), ACCENT));
                row.push(Span::styled("●", ACCENT));
                row.push(Span::styled("─".repeat(track - 1 - on), DIM));
                row.push(Span::raw(format!(" {}", openui::eval::num_text(v))));
                Block::of(wrap(&row, width)).hit_sides(
                    key,
                    Does::Nothing,
                    to(v - step),
                    to(v + step),
                )
            }
            name => {
                let rows = match (name, n.arg("rows").num()) {
                    ("TextArea", r) if r >= 2.0 => r as usize,
                    ("TextArea", _) => 3,
                    _ => 1,
                };
                let field = Field::Var {
                    name: var.clone(),
                    number: n.str("type") == "number",
                };
                self.field(key, value.text(), &n.str("placeholder"), rows, width, field)
            }
        }
    }

    // ------------------------------------------------------------ lessons

    fn lesson(&self, n: &Node, width: usize, at: &At) -> Block {
        let parts = nodes(n.arg("parts"), "LessonPart");
        let count = parts.len();
        let mut out = Block::default();
        if let Some(goal) = n.opt("goal") {
            let mut row = vec![Span::styled("By the end: ", ACCENT)];
            row.extend(rich(&goal, Style::new()));
            out.append(Block::of(wrap(&row, width)));
        }
        if count == 0 {
            out.stack(para("Writing the first part…", width, DIM), 1);
            return out;
        }
        let got = |i: usize| at.key(format!("got{i}"));
        let done = |i: usize| self.place(&got(i)) == Some(1);
        if !self.live {
            // In the chat, what it covers: it's taken in the viewer.
            let mut list = Block::default();
            for (i, part) in parts.iter().enumerate() {
                let mut row = rich(&part.str("title"), BOLD);
                if let Some(level) = part.opt("level") {
                    row.push(Span::styled(format!("  {}", plain(&level)), DIM));
                }
                let room = count.to_string().len() + 2;
                list.append(
                    Block::of(wrap(&row, width.saturating_sub(room).max(1))).indent(
                        Span::styled(format!("{:<room$}", format!("{}.", i + 1)), ACCENT),
                        Span::raw(" ".repeat(room)),
                    ),
                );
            }
            out.stack(list, 1);
            return out.hit(&at.path, Does::Top);
        }
        let current = self.place(&at.path).unwrap_or(0).min(count - 1);
        let labels: Vec<String> = parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mark = if done(i) {
                    "✓".to_string()
                } else if self.talk.iter().any(|e| e.part == i + 1) {
                    format!("{}…", i + 1)
                } else {
                    (i + 1).to_string()
                };
                format!("{mark} {}", p.str("title"))
            })
            .collect();
        let to = |i: usize| Does::Place(at.path.clone(), i);
        out.stack(self.choices(&at.path, &labels, Some(current), width, to), 1);
        out.push(vec![Span::styled("─".repeat(width), FRAME)]);

        let part = &parts[current];
        let inside = at.to(format!("p{current}"));
        let title = part.str("title");
        let mut level = format!("Part {} of {count}", current + 1);
        if let Some(l) = part.opt("level") {
            level.push_str(&format!(" · {l}"));
        }
        out.append(para(&level, width, DIM));
        out.append(para(&title, width, BOLD));
        out.stack(self.column(part.arg("content"), width, &inside, 1), 1);

        let marker = lesson::marker(self.title, current + 1, &title);
        let checks = flat(part.arg("checks"));
        for (j, check) in checks.iter().enumerate() {
            let Value::Node(c) = check else { continue };
            let at = inside.to(format!("c{j}"));
            let block = match c.name.as_str() {
                "QuickCheck" => self.quick_check(c, width, &at),
                "Check" => self.check(c, width, &at, current + 1, &marker),
                _ => continue,
            };
            if j == 0 {
                let head = ACCENT.add_modifier(Modifier::BOLD);
                out.stack(para("Check your understanding", width, head), 1);
            }
            out.stack(block, if j == 0 { 0 } else { 1 });
        }
        out.stack(self.discussion(width, &inside, current + 1, &marker), 1);

        let understood = (0..count).filter(|i| done(*i)).count();
        let last = current + 1 == count;
        let next = if !last {
            "I've got this, next →"
        } else if understood == count {
            "✓ You've got it all"
        } else {
            "I understand this part"
        };
        let mut does = vec![Does::Place(got(current), 1)];
        if !last {
            does.extend([to(current + 1), Does::Top]);
        }
        let mut nav = Vec::new();
        if current > 0 {
            nav.push(self.button("← Back", BOLD, width).hit(
                &at.key("back"),
                Does::Many(vec![to(current - 1), Does::Top]),
            ));
        }
        nav.push(
            self.button(next, ACCENT.add_modifier(Modifier::BOLD), width)
                .hit(&at.key("next"), Does::Many(does)),
        );
        nav.push(para(
            &format!("{understood} of {count} understood"),
            width,
            DIM,
        ));
        out.stack(Block::flow(nav, width, 2, 0), 1);
        out
    }

    /// An open question: the answer goes to the agent, whose feedback is in the discussion.
    fn check(&self, n: &Node, width: usize, at: &At, part: usize, marker: &str) -> Block {
        let question = n.str("question");
        let answered = self.talk.iter().any(|e| {
            e.part == part
                && lesson::says::answered(&e.asked).is_some_and(|(q, _)| q == question.trim())
        });
        let mark = match answered {
            true => Span::styled("✓ ", toned("good")),
            false => Span::styled("? ", ACCENT),
        };
        let inner = width.saturating_sub(2).max(1);
        let mut out = para(&question, inner, Style::new());
        let more = |name: &str, label: &str, text: String, open: bool| {
            let key = at.key(name);
            let open = self.place(&key).map_or(open, |p| p == 1);
            let mut b = self.opens(label, DIM, open, inner, &key);
            if open {
                let pad = Span::raw("  ");
                b.append(
                    para(&text, inner.saturating_sub(2), Style::new()).indent(pad.clone(), pad),
                );
            }
            b
        };
        if let Some(hint) = n.opt("hint") {
            out.append(more("hint", "Hint", hint, false));
        }
        let field = Field::Draft {
            marker: marker.to_string(),
            question: Some(question.clone()),
        };
        let key = at.key("answer");
        let draft = self.ui.drafts.get(&key).cloned().unwrap_or_default();
        let hint = match answered {
            true => "Answer again, or differently…",
            false => "Your answer, in your own words…",
        };
        out.append(self.field(&key, draft, hint, 2, inner, field));
        if answered {
            out.append(para("Feedback is in the discussion below.", inner, DIM));
            if let Some(points) = n.opt("keyPoints") {
                out.append(more("points", "What a good answer covers", points, true));
            }
        }
        out.indent(mark, Span::raw("  "))
    }

    /// A multiple-choice question, answered on the spot; with several right answers, they're
    /// ticked and then checked.
    fn quick_check(&self, n: &Node, width: usize, at: &At) -> Block {
        let options: Vec<String> = n.arg("options").items().iter().map(Value::text).collect();
        let right = right_options(n.arg("answer"), &options);
        let several = right.len() > 1;
        let picked = |k: usize| self.place(&at.key(format!("o{k}"))) == Some(1);
        let checked = self.place(&at.key("checked")) == Some(1);
        let correct = checked && (0..options.len()).all(|k| picked(k) == right.contains(&k));
        let inner = width.saturating_sub(2).max(1);
        let mut out = para(&n.str("question"), inner, Style::new());
        if several && !checked {
            let note = "More than one is right: pick every one that is.";
            out.append(para(note, inner, DIM));
        }
        for (k, option) in options.iter().enumerate() {
            let on = picked(k);
            let (mark, style) = match (checked, right.contains(&k), on) {
                (true, true, _) => ("✓", toned("good")),
                (true, false, true) => ("✗", toned("bad")),
                (true, false, false) => (" ", DIM),
                (false, _, true) => ("●", ACCENT),
                (false, _, false) => ("○", Style::new()),
            };
            let letter = (b'A' + (k % 26) as u8) as char;
            let line = para(option, inner.saturating_sub(5), style).indent(
                Span::styled(format!("{mark} {letter}. "), style),
                Span::raw("     "),
            );
            let key = at.key(format!("o{k}"));
            let does = if several {
                Does::Place(key.clone(), !on as usize)
            } else {
                // One answer: picking it is the answer, and another can be tried.
                let mut does: Vec<Does> = (0..options.len())
                    .map(|o| Does::Place(at.key(format!("o{o}")), (o == k) as usize))
                    .collect();
                does.push(Does::Place(at.key("checked"), 1));
                Does::Many(does)
            };
            out.append(if several && checked {
                line
            } else {
                line.hit(&key, does)
            });
        }
        if several && !checked {
            let any = (0..options.len()).any(picked);
            let button = self.button("Check", if any { BOLD } else { DIM }, inner);
            out.append(match any {
                true => button.hit(&at.key("check"), Does::Place(at.key("checked"), 1)),
                false => button,
            });
        }
        if checked {
            let (word, style) = match correct {
                true => ("Right. ", toned("good")),
                false => ("Not quite. ", toned("bad")),
            };
            let mut row = vec![Span::styled(word, style.add_modifier(Modifier::BOLD))];
            row.extend(rich(&n.str("why"), Style::new()));
            out.append(Block::of(wrap(&row, inner)));
        }
        let mark = match correct {
            true => Span::styled("✓ ", toned("good")),
            false => Span::styled("? ", ACCENT),
        };
        out.indent(mark, Span::raw("  "))
    }

    /// What was said about this part, and where to say more.
    fn discussion(&self, width: usize, at: &At, part: usize, marker: &str) -> Block {
        let inner = width.saturating_sub(2).max(1);
        let talk: Vec<&Exchange> = self.talk.iter().filter(|e| e.part == part).collect();
        let head = if talk.is_empty() {
            "Questions?"
        } else {
            "Discussion"
        };
        let mut out = para(head, width, ACCENT.add_modifier(Modifier::BOLD));
        for e in talk {
            let you = Span::styled("› ", ACCENT.add_modifier(Modifier::BOLD));
            let mut asked = Block::default();
            match lesson::says::answered(&e.asked) {
                Some((q, a)) => {
                    asked.append(para(&format!("Answering: {q}"), inner, DIM));
                    asked.append(para(a, inner, BOLD));
                }
                None => asked.append(para(&e.asked, inner, BOLD)),
            }
            out.stack(asked.indent(you, Span::raw("  ")), 0);
            let pad = Span::raw("  ");
            let reply = match (e.reply.is_empty(), e.waiting) {
                (true, true) => para("Thinking…", inner, DIM),
                (true, false) => para("No reply.", inner, DIM),
                _ => prose(&e.reply, inner),
            };
            out.append(reply.indent(pad.clone(), pad));
        }
        let key = at.key("ask");
        let draft = self.ui.drafts.get(&key).cloned().unwrap_or_default();
        let field = Field::Draft {
            marker: marker.to_string(),
            question: None,
        };
        let hint = "Ask about this part, or answer the tutor's question…";
        out.append(self.field(&key, draft, hint, 2, width, field));
        out
    }
}

/// Text that's a paragraph, or markdown when it's written as more than one.
fn text(s: &str, width: usize, style: Style) -> Block {
    if t::is_document(s) {
        prose(s, width)
    } else {
        para(s, width, style)
    }
}

/// The running text of a markdown document: what's in code, GitHub reads nothing in.
fn code_free(md: &str) -> Vec<String> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let mut code = false;
    let mut out = Vec::new();
    for event in Parser::new_ext(md, Options::ENABLE_GFM) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code = true,
            Event::End(TagEnd::CodeBlock) => code = false,
            Event::Text(text) if !code => out.push(text.to_string()),
            _ => {}
        }
    }
    out
}

fn diff(n: &Node, width: usize) -> Block {
    let file = n.str("file");
    let rows = t::diff_rows(&n.str("patch"));
    let count = |kind| rows.iter().filter(|r| r.kind == kind).count();
    let (adds, dels) = (count(DiffKind::Add), count(DiffKind::Del));
    let digits = rows
        .iter()
        .filter_map(|r| r.old.max(r.new))
        .max()
        .map_or(0, |n| n.to_string().len());
    let mut head = vec![Span::styled("╭─ ", FRAME), Span::styled(plain(&file), BOLD)];
    if adds > 0 {
        head.push(Span::styled(format!(" +{adds}"), toned("good")));
    }
    if dels > 0 {
        head.push(Span::styled(format!(" −{dels}"), toned("bad")));
    }
    let mut out = Block::of(wrap(&head, width));
    let bar = Span::styled("│ ", FRAME);
    let inner = width.saturating_sub(2).max(1);
    if let Some(note) = n.opt("note") {
        out.append(para(&note, inner, DIM).indent(bar.clone(), bar.clone()));
    }
    let language = code::language_of(&file);
    for r in &rows {
        let (sign, style) = match r.kind {
            DiffKind::Hunk => {
                let label = plain(&hunk_label(&r.text));
                out.push(vec![
                    bar.clone(),
                    Span::styled(format!("┄ {label}"), toned("accent")),
                ]);
                continue;
            }
            DiffKind::Gap => {
                out.push(vec![bar.clone(), Span::styled("⋯", DIM)]);
                continue;
            }
            DiffKind::Meta => {
                out.push(vec![bar.clone(), Span::styled(plain(&r.text), DIM)]);
                continue;
            }
            DiffKind::Add => ("+", toned("good")),
            DiffKind::Del => ("−", toned("bad")),
            DiffKind::Context => (" ", DIM),
        };
        let number = r.new.or(r.old).map_or(String::new(), |n| n.to_string());
        let lead = digits + 3;
        let text = r.text.replace('\t', "    ");
        let line = highlight_alone(&language, &text);
        for (j, part) in wrap_hard(&line, inner.saturating_sub(lead).max(1))
            .into_iter()
            .enumerate()
        {
            let number = if j == 0 { number.as_str() } else { "" };
            let mut row = vec![
                bar.clone(),
                Span::styled(format!("{number:>digits$} "), DIM),
                Span::styled(format!("{sign} "), style),
            ];
            row.extend(part);
            out.push(row);
        }
    }
    out.push(vec![Span::styled("╰─", FRAME)]);
    out
}

/// The controls Tab goes through, in order.
pub(super) fn stops(hits: &[Hit]) -> Vec<&Hit> {
    let mut stops: Vec<&Hit> = hits.iter().filter(|h| h.stop).collect();
    stops.sort_by_key(|h| (h.y, h.x));
    stops
}

/// Whether a part of a drawn artifact does something in the viewer that the chat can't.
pub(super) fn is_used(hit: &Hit) -> bool {
    !matches!(hit.does, Does::Copy(_) | Does::OpenFile(_))
}

/// The whole of a document at `width`, and what's wrong with it.
pub(super) fn document(
    source: &str,
    ui: &Ui,
    talk: &[Exchange],
    live: bool,
    width: usize,
) -> Option<(Block, Vec<String>)> {
    let program = openui::parse(source);
    let mut state = ui.set.clone();
    openui::init_state(&program, &mut state);
    let mut eval = openui::Eval::new(&program, &state);
    let root = eval.root()?;
    let problems = if live {
        openui::problems(source)
    } else {
        Vec::new()
    };
    let title = openui::title(source).unwrap_or_default();
    let draw = Draw {
        state: &state,
        ui,
        live,
        title: &title,
        talk,
    };
    let mut block = draw.node(&root, width, &At::root());
    for row in &mut block.rows {
        *row = clip(std::mem::take(row), width);
    }
    (!block.is_empty()).then_some((block, problems))
}
