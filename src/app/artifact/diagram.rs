//! Diagrams in box-drawing characters: a `Flow`'s chain, a `Diagram`'s boxes and arrows
//! (placed by `openui::graph`, joined here) and a `Sequence`'s messages.

use openui::graph::{self, Slot};
use openui::{Node, parts};
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::block::{Block, Row};
use super::render::{BOLD, DIM, para, plain, rich, toned};
use crate::app::markdown::{push_text, spans_width};

const N: u8 = 1;
const E: u8 = 2;
const S: u8 = 4;
const W: u8 = 8;

const LINE: Style = Style::new().fg(Color::Gray);

#[derive(Clone, Default)]
struct Cell {
    /// The sides a line leaves this cell by.
    sides: u8,
    dashed: bool,
    /// What's written here instead; empty for the second half of a wide character.
    text: Option<String>,
    style: Style,
}

/// A grid of characters lines and words are drawn on; lines that meet are joined.
struct Canvas {
    width: usize,
    rows: Vec<Vec<Cell>>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            rows: vec![vec![Cell::default(); width]; height],
        }
    }

    fn side(&mut self, x: usize, y: usize, side: u8, style: Style, dashed: bool) {
        if let Some(cell) = self.rows.get_mut(y).and_then(|r| r.get_mut(x)) {
            if cell.sides == 0 {
                (cell.style, cell.dashed) = (style, dashed);
            }
            cell.dashed &= dashed;
            cell.sides |= side;
        }
    }

    /// A line along `points`, each straight across or down from the one before.
    fn line(&mut self, points: &[(usize, usize)], style: Style, dashed: bool) {
        for pair in points.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            for x in x0.min(x1)..x0.max(x1) {
                self.side(x, y0, E, style, dashed);
                self.side(x + 1, y0, W, style, dashed);
            }
            for y in y0.min(y1)..y0.max(y1) {
                self.side(x1, y, S, style, dashed);
                self.side(x1, y + 1, N, style, dashed);
            }
        }
    }

    fn write(&mut self, x: usize, y: usize, row: &[Span<'static>]) {
        let mut x = x;
        for span in row {
            for g in span.content.graphemes(true) {
                let w = g.width();
                for i in 0..w {
                    if let Some(cell) = self.rows.get_mut(y).and_then(|r| r.get_mut(x + i)) {
                        *cell = Cell {
                            text: Some(if i == 0 { g.to_string() } else { String::new() }),
                            style: span.style,
                            ..Cell::default()
                        };
                    }
                }
                x += w;
            }
        }
    }

    fn free(&self, x: usize, y: usize, width: usize) -> bool {
        x + width <= self.width
            && self.rows.get(y).is_some_and(|r| {
                r[x..x + width]
                    .iter()
                    .all(|c| c.sides == 0 && c.text.is_none())
            })
    }

    fn block(self) -> Block {
        let rows = self.rows.into_iter().map(|cells| {
            let mut row = Row::new();
            for cell in cells {
                match cell.text {
                    Some(text) => push_text(&mut row, &text, cell.style),
                    None => push_text(&mut row, glyph(cell.sides, cell.dashed), cell.style),
                }
            }
            row
        });
        Block::of(rows.collect())
    }
}

fn glyph(sides: u8, dashed: bool) -> &'static str {
    const NS: u8 = N | S;
    const EW: u8 = E | W;
    match sides {
        0 => " ",
        N | S | NS if dashed => "┆",
        E | W | EW if dashed => "┄",
        N | S | NS => "│",
        E | W | EW => "─",
        s if s == S | E => "╭",
        s if s == S | W => "╮",
        s if s == N | E => "╰",
        s if s == N | W => "╯",
        s if s == NS | E => "├",
        s if s == NS | W => "┤",
        s if s == EW | S => "┬",
        s if s == EW | N => "┴",
        _ => "┼",
    }
}

/// What a box says: its label, and a muted line under it.
fn inside(label: &str, detail: Option<&str>, width: usize) -> Block {
    let mut out = para(label, width, BOLD);
    if let Some(d) = detail {
        out.append(para(d, width, DIM));
    }
    out
}

fn natural(label: &str, detail: Option<&str>, most: usize) -> usize {
    let wide = |s: &str| spans_width(&rich(s, Style::new()));
    wide(label).max(detail.map_or(0, wide)).clamp(1, most)
}

// ---------------------------------------------------------------- flow

/// A chain of steps: boxes in a row when they fit, or else one under another.
pub(super) fn flow(steps: &[Node], down: bool, width: usize) -> Block {
    let count = steps.len();
    if count == 0 {
        return Block::default();
    }
    const ARROW: usize = 3;
    let arrows = ARROW * (count - 1);
    let most = (width.saturating_sub(arrows) / count).saturating_sub(4);
    let sizes: Vec<(String, Option<String>, Style)> = steps
        .iter()
        .map(|s| (s.str("label"), s.opt("detail"), toned(&s.str("tone"))))
        .collect();
    if !down && most >= 9 {
        let boxes: Vec<(Block, usize)> = sizes
            .iter()
            .map(|(label, detail, _)| {
                let w = natural(label, detail.as_deref(), most);
                (inside(label, detail.as_deref(), w), w + 4)
            })
            .collect();
        let tall = boxes.iter().map(|b| b.0.rows.len()).max().unwrap_or(1);
        let mut line = Vec::new();
        for (i, ((mut body, w), (_, _, style))) in boxes.into_iter().zip(&sizes).enumerate() {
            if i > 0 {
                let mut arrow = vec![Row::new(); tall.div_ceil(2)];
                arrow.push(vec![Span::styled("──▶", LINE)]);
                line.push((Block::of(arrow), ARROW));
            }
            body.rows.resize(tall, Row::new());
            line.push((body.frame(w, *style, None), w));
        }
        return Block::beside(line, 0);
    }
    let mut out = Block::default();
    for (i, (label, detail, style)) in sizes.iter().enumerate() {
        let rail = if i + 1 < count { "│ " } else { "  " };
        out.append(
            inside(label, detail.as_deref(), width.saturating_sub(2).max(1))
                .indent(Span::styled("● ", *style), Span::styled(rail, LINE)),
        );
        if i + 1 < count {
            out.push(vec![Span::styled("▼", LINE)]);
        }
    }
    out
}

// ---------------------------------------------------------------- diagram

/// One arrow's stretch between a row and the next, from `x0` under the one to `x1` over
/// the other.
struct Stretch {
    x0: usize,
    x1: usize,
    lane: usize,
}

/// Gives each stretch of a gap that runs sideways a line of its own where it would run
/// into another, and says how many lines there are.
fn lanes(stretches: &mut [&mut Stretch]) -> usize {
    let mut left: Vec<usize> = (0..stretches.len())
        .filter(|i| stretches[*i].x0 != stretches[*i].x1)
        .collect();
    let mut lane = 0;
    while !left.is_empty() {
        let range = |i: usize| {
            let s = &stretches[i];
            (s.x0.min(s.x1), s.x0.max(s.x1))
        };
        let mut taken: Vec<usize> = Vec::new();
        for &i in &left {
            // One that comes down where another leaves waits for it to have turned off.
            let waits = left
                .iter()
                .any(|&j| j != i && stretches[j].x0 == stretches[i].x1);
            let (a, b) = range(i);
            let clear = taken.iter().all(|&j| {
                let (c, d) = range(j);
                b < c || d < a
            });
            if !waits && clear {
                taken.push(i);
            }
        }
        // All waiting for each other: one has to go first.
        if taken.is_empty() {
            taken.push(left[0]);
        }
        left.retain(|i| !taken.contains(i));
        for i in taken {
            stretches[i].lane = lane;
        }
        lane += 1;
    }
    lane
}

pub(super) fn diagram(n: &Node, width: usize) -> Block {
    let (boxes, arrows) = parts::diagram(n);
    if boxes.is_empty() {
        return Block::default();
    }
    let pairs: Vec<(usize, usize)> = arrows.iter().map(|a| (a.from, a.to)).collect();
    let layout = graph::layout(boxes.len(), &pairs);
    let listed = |i: usize| {
        let a = &arrows[i];
        let mut row = rich(&boxes[a.from].label, BOLD);
        let arrow = if a.from == a.to { " ↻ " } else { " → " };
        row.push(Span::styled(arrow, LINE));
        if a.from != a.to {
            row.extend(rich(&boxes[a.to].label, BOLD));
        }
        if let Some(label) = &a.label {
            row.push(Span::styled(format!("  {}", plain(label)), DIM));
        }
        Block::of(crate::app::markdown::wrap(&row, width))
    };

    // How wide the boxes are, and how far apart.
    let most = boxes
        .iter()
        .map(|b| natural(&b.label, b.detail.as_deref(), 26))
        .max()
        .unwrap_or(1)
        .max(6);
    let across = layout.width().max(1);
    let total = (across * (most + 7)).min(width);
    let slot = total / across;
    if slot < 12 {
        // Too narrow to draw: what there is, and what leads where.
        let mut out = Block::default();
        for b in boxes.iter().filter(|b| b.detail.is_some()) {
            out.append(inside(&b.label, b.detail.as_deref(), width));
        }
        let mut list = Block::default();
        for i in 0..arrows.len() {
            list.append(listed(i));
        }
        out.stack(list, 1);
        return out;
    }
    let centre = |row: usize, place: usize| (layout.x(row, place) * total as f64) as usize;

    // Each box, by its node: its left edge, its width and what it says.
    let mut placed: Vec<(usize, usize, Block)> = boxes
        .iter()
        .map(|b| {
            let w = natural(&b.label, b.detail.as_deref(), (slot - 2 - 4).min(26));
            (0, w + 4, inside(&b.label, b.detail.as_deref(), w))
        })
        .collect();
    let mut heights = Vec::new();
    for (r, row) in layout.rows.iter().enumerate() {
        let mut tall = 1;
        for (p, slot) in row.iter().enumerate() {
            if let Slot::Node(i) = slot {
                let (x, w, body) = &mut placed[*i];
                *x = centre(r, p).saturating_sub(*w / 2);
                tall = tall.max(body.rows.len() + 2);
            }
        }
        heights.push(tall);
    }
    let node_at = |(r, p): (usize, usize)| match layout.rows[r][p] {
        Slot::Node(i) => Some(i),
        Slot::Pass => None,
    };

    // Where each arrow meets its boxes: those of one side of a box are spread along it, in
    // the order of where they lead.
    let routes: Vec<&graph::Route> = layout
        .routes
        .iter()
        .filter(|r| r.points.len() >= 2)
        .collect();
    let mut xs: Vec<Vec<usize>> = routes
        .iter()
        .map(|r| r.points.iter().map(|(a, b)| centre(*a, *b)).collect())
        .collect();
    let centres = xs.clone();
    let mut alone = vec![[false; 2]; routes.len()];
    for (i, (x, w, _)) in placed.iter().enumerate() {
        for (end, top) in [(0, false), (1, true)] {
            let at = |k: usize| if top { routes[k].points.len() - 1 } else { 0 };
            let next = |k: usize| if top { at(k) - 1 } else { 1 };
            let mut here: Vec<usize> = (0..routes.len())
                .filter(|&k| node_at(routes[k].points[at(k)]) == Some(i))
                .collect();
            here.sort_by_key(|&k| centres[k][next(k)]);
            let (count, room) = (here.len(), w - 2);
            for (order, k) in here.into_iter().enumerate() {
                xs[k][at(k)] = x + 1 + (2 * order + 1) * room / (2 * count);
                alone[k][end] = count == 1;
            }
        }
    }
    // An arrow that nearly runs straight does.
    for (k, route) in routes.iter().enumerate() {
        let within = |point: usize, x: usize| {
            node_at(route.points[point]).is_some_and(|i| {
                let (left, w, _) = &placed[i];
                x > *left && x < left + w - 1
            })
        };
        let last = route.points.len() - 1;
        if alone[k][1] && within(last, xs[k][last - 1]) {
            xs[k][last] = xs[k][last - 1];
        } else if alone[k][0] && within(0, xs[k][1]) {
            xs[k][0] = xs[k][1];
        }
    }

    // The gaps between rows, as tall as what runs through them needs.
    let mut stretches: Vec<Vec<Stretch>> = xs
        .iter()
        .map(|x| {
            x.windows(2)
                .map(|p| Stretch {
                    x0: p[0],
                    x1: p[1],
                    lane: 0,
                })
                .collect()
        })
        .collect();
    // An arrow's words go by the box it leaves.
    let worded = |gap: usize| {
        routes.iter().any(|r| {
            let leaves = match r.up {
                true => r.points[r.points.len() - 1].0 - 1,
                false => r.points[0].0,
            };
            leaves == gap && arrows[r.edge].label.is_some()
        })
    };
    let mut tops = vec![0];
    for r in 0..heights.len().saturating_sub(1) {
        let mut here: Vec<&mut Stretch> = stretches
            .iter_mut()
            .zip(&routes)
            .filter_map(|(s, route)| s.get_mut(r.checked_sub(route.points[0].0)?))
            .collect();
        let gap = 2 + lanes(&mut here) + worded(r) as usize;
        tops.push(tops[r] + heights[r] + gap);
    }
    let height = tops[tops.len() - 1] + heights[heights.len() - 1];

    let mut canvas = Canvas::new(width, height);
    for (r, row) in layout.rows.iter().enumerate() {
        for slot in row {
            let Slot::Node(i) = slot else { continue };
            let (x, w, body) = &placed[*i];
            let (y, h) = (tops[r], body.rows.len() + 1);
            let style = toned(&boxes[*i].tone);
            let (right, bottom) = (x + w - 1, y + h);
            canvas.line(
                &[(*x, y), (right, y), (right, bottom), (*x, bottom), (*x, y)],
                style,
                false,
            );
            for (j, line) in body.rows.iter().enumerate() {
                let spare = (w - 4).saturating_sub(spans_width(line));
                canvas.write(x + 2 + spare / 2, y + 1 + j, line);
            }
        }
    }
    // The bottom of the box a route starts at.
    let bottom = |point: (usize, usize)| {
        let tall = node_at(point).map_or(heights[point.0], |i| placed[i].2.rows.len() + 2);
        tops[point.0] + tall - 1
    };
    let mut paths: Vec<Vec<(usize, usize)>> = Vec::new();
    for ((route, x), stretch) in routes.iter().zip(&xs).zip(&stretches) {
        let last = route.points.len() - 1;
        let start = bottom(route.points[0]) + route.up as usize;
        let end = tops[route.points[last].0] - !route.up as usize;
        let mut path = vec![(x[0], start)];
        for (i, s) in stretch.iter().enumerate() {
            let row = route.points[i].0;
            if s.x0 != s.x1 {
                let y = tops[row] + heights[row] + 1 + s.lane;
                path.extend([(s.x0, y), (s.x1, y)]);
            }
        }
        path.push((x[last], end));
        let arrow = &arrows[route.edge];
        canvas.line(&path, LINE, arrow.dashed);
        let (at, head) = if route.up {
            (path[0], "▲")
        } else {
            (path[path.len() - 1], "▼")
        };
        canvas.write(at.0, at.1, &[Span::styled(head, LINE)]);
        paths.push(path);
    }
    // The words on the arrows, beside them where there's room; what has none is listed.
    let mut notes = Block::default();
    for (route, path) in routes.iter().zip(&paths) {
        let Some(label) = &arrows[route.edge].label else {
            continue;
        };
        let words = plain(label);
        let w = words.width();
        let mut spots: Vec<(usize, usize)> = path
            .windows(2)
            .filter(|p| p[0].0 == p[1].0)
            .flat_map(|p| (p[0].1..=p[1].1).map(|y| (p[0].0, y)))
            .filter(|(_, y)| {
                // Between the rows, not beside a box.
                (0..tops.len()).all(|r| *y < tops[r] || *y >= tops[r] + heights[r])
            })
            .collect();
        if route.up {
            spots.reverse();
        }
        let spot = spots.iter().find_map(|&(x, y)| {
            // A space on each side of it, so that it's no one else's.
            if canvas.free(x + 1, y, w + 2) || (x + w + 2 == width && canvas.free(x + 1, y, w + 1))
            {
                return Some((x + 2, y));
            }
            let from = x.checked_sub(w + 1)?;
            let (start, room) = match from {
                0 => (0, w + 1),
                _ => (from - 1, w + 2),
            };
            canvas.free(start, y, room).then_some((from, y))
        });
        match spot {
            Some((x, y)) => {
                canvas.write(x, y, &[Span::styled(words, Style::new().fg(Color::Cyan))])
            }
            None => notes.append(listed(route.edge)),
        }
    }
    for (i, a) in arrows.iter().enumerate() {
        if a.from == a.to {
            notes.append(listed(i));
        }
    }
    let mut out = canvas.block();
    out.stack(notes, 1);
    out
}

// ---------------------------------------------------------------- sequence

pub(super) fn sequence(n: &Node, width: usize) -> Block {
    let (actors, messages) = parts::sequence(n);
    let count = actors.len();
    if count == 0 {
        return Block::default();
    }
    let most = actors
        .iter()
        .map(|a| spans_width(&rich(a, BOLD)))
        .max()
        .unwrap_or(0);
    // No wider than it has use for.
    let total = width.min(count * (most + 4).max(30));
    let slot = total / count;
    if slot < 12 {
        let mut out = Block::default();
        for (i, (from, to, m)) in messages.iter().enumerate() {
            let way = match from == to {
                true => actors[*from].clone(),
                false => format!("{} → {}", actors[*from], actors[*to]),
            };
            out.append(para(&format!("{}. {way}", i + 1), width, BOLD));
            let said = inside_message(m, width.saturating_sub(3).max(1));
            out.append(said.indent(Span::raw("   "), Span::raw("   ")));
        }
        return out;
    }
    let lane = |i: usize| (2 * i + 1) * total / (2 * count);

    // The names, over their lines.
    let names: Vec<(Block, usize)> = actors
        .iter()
        .map(|a| {
            let mut b = para(a, slot - 2, BOLD);
            for row in &mut b.rows {
                let spare = (slot - spans_width(row)) / 2;
                row.insert(0, Span::raw(" ".repeat(spare)));
            }
            (b, slot)
        })
        .collect();
    let mut out = Block::beside(names, 0);

    let mut drawn = Vec::new();
    let mut height = 1;
    for (i, (from, to, m)) in messages.iter().enumerate() {
        let (left, right) = (lane(*from.min(to)), lane(*from.max(to)));
        let number = format!("{} ", i + 1);
        // Words start at the arrow's left end, or end at its right one, whichever leaves
        // them the most room.
        let rightward = left + right <= total;
        let room = match rightward {
            true => total - left - 2,
            false => right - 1,
        };
        let text = inside_message(m, room.saturating_sub(number.width()).clamp(1, 60)).indent(
            Span::styled(number.clone(), DIM),
            Span::raw(" ".repeat(number.width())),
        );
        let x = match rightward {
            true => left + 2,
            false => right.saturating_sub(text.width() + 1),
        };
        let y = height;
        height += text.rows.len() + (from != to) as usize + 1;
        drawn.push((x, y, text, *from, *to, m));
    }
    let mut canvas = Canvas::new(width, height);
    for i in 0..count {
        canvas.line(&[(lane(i), 0), (lane(i), height - 1)], DIM, false);
    }
    for (x, y, text, from, to, m) in drawn {
        let tone = m.str("tone");
        let style = match tone.as_str() {
            "" | "neutral" | "dashed" => LINE,
            tone => toned(tone),
        };
        for (j, row) in text.rows.iter().enumerate() {
            canvas.write(x, y + j, row);
        }
        if from == to {
            canvas.write(lane(from), y, &[Span::styled("●", style)]);
            continue;
        }
        let y = y + text.rows.len();
        // A tone that's a style is a slip worth reading as it was meant.
        let dashed = m.str("style") == "dashed" || tone == "dashed";
        let (a, b) = (lane(from), lane(to));
        let (start, end, head) = match a < b {
            true => (a + 1, b - 1, "▶"),
            false => (b + 1, a - 1, "◀"),
        };
        let stroke = if dashed { "┄" } else { "─" };
        canvas.write(
            start,
            y,
            &[Span::styled(stroke.repeat(end + 1 - start), style)],
        );
        let at = if a < b { end } else { start };
        canvas.write(at, y, &[Span::styled(head, style)]);
    }
    out.append(canvas.block());
    out
}

fn inside_message(m: &Node, width: usize) -> Block {
    let mut out = para(&m.str("label"), width, Style::new());
    if let Some(d) = m.opt("detail") {
        out.append(para(&d, width, DIM));
    }
    out
}
