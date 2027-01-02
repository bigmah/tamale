//! Charts in characters: bars in blocks, lines in braille, shares of a whole as bars.

use openui::parts::{nodes, number};
use openui::text as t;
use openui::{Node, Value};
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use unicode_width::UnicodeWidthStr;

use super::block::{Block, Row, clip, pad};
use super::render::{BOLD, DIM, para, plain, rich, tone};
use crate::app::markdown::{spans_width, wrap};

/// The colours series take in order, when they have no tone of their own.
const PALETTE: [Color; 8] = [
    Color::Cyan,
    Color::Magenta,
    Color::Yellow,
    Color::Green,
    Color::Blue,
    Color::LightRed,
    Color::LightCyan,
    Color::LightMagenta,
];
/// Eighths of a block, from the left and from the bottom.
const ACROSS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
const UP: [&str; 8] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
const HEIGHT: usize = 8;

struct Series {
    name: String,
    values: Vec<Option<f64>>,
    style: Style,
}

impl Series {
    fn at(&self, i: usize) -> Option<f64> {
        self.values.get(i).copied().flatten()
    }
}

fn colour(name: &str, index: usize) -> Style {
    Style::new().fg(match name {
        "neutral" => Color::Gray,
        name => tone(name).unwrap_or(PALETTE[index % PALETTE.len()]),
    })
}

fn short(s: &str, width: usize) -> String {
    let row = clip(vec![Span::raw(plain(s))], width);
    if s.width() <= width || width < 2 {
        return row.into_iter().map(|s| s.content).collect();
    }
    let row = clip(row, width - 1);
    format!(
        "{}…",
        row.iter().map(|s| s.content.as_ref()).collect::<String>()
    )
}

/// A chart, with the point `picked` read out, and how many points it has to pick from.
pub(super) fn chart(n: &Node, width: usize, picked: Option<usize>) -> (Block, usize) {
    let labels: Vec<String> = n.arg("labels").items().iter().map(Value::text).collect();
    let series: Vec<Series> = if n.name == "PieChart" {
        vec![Series {
            name: String::new(),
            values: n.arg("values").items().iter().map(number).collect(),
            style: Style::new(),
        }]
    } else {
        nodes(n.arg("series"), "Series")
            .iter()
            .enumerate()
            .map(|(i, s)| Series {
                name: s.str("name"),
                values: s.arg("values").items().iter().map(number).collect(),
                style: colour(&s.str("tone"), i),
            })
            .collect()
    };
    let points = series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0)
        .max(labels.len());
    if points == 0 || series.iter().all(|s| s.values.iter().all(Option::is_none)) {
        return (Block::default(), 0);
    }
    let stacked = n.str("variant") == "stacked" && series.len() > 1;
    let mut out = Block::default();
    if let Some(y) = n.opt("yLabel") {
        out.append(para(&y, width, DIM));
    }
    if series.len() > 1 {
        let names = series
            .iter()
            .map(|s| {
                let mut row = vec![Span::styled("■ ", s.style)];
                row.extend(rich(&s.name, Style::new()));
                Block::of(wrap(&row, width))
            })
            .collect();
        out.append(Block::flow(names, width, 2, 0));
    }
    out.append(match n.name.as_str() {
        "PieChart" => shares(&labels, &series[0], width),
        "LineChart" => lines(&labels, &series, points, width, false, picked),
        "AreaChart" => lines(&labels, &series, points, width, true, picked),
        "BarChart" => columns(&labels, &series, points, width, stacked)
            .unwrap_or_else(|| bars(&labels, &series, points, width, stacked)),
        _ => bars(&labels, &series, points, width, stacked),
    });
    if let Some(x) = n.opt("xLabel") {
        out.append(para(&x, width, DIM));
    }
    if let Some(p) = picked.filter(|p| *p < points) {
        let mut row = vec![Span::styled(
            format!("{}  ", plain(labels.get(p).map_or("", |l| l))),
            BOLD,
        )];
        for s in &series {
            let Some(v) = s.at(p) else { continue };
            if series.len() > 1 {
                row.push(Span::styled(format!("{} ", plain(&s.name)), s.style));
            }
            row.push(Span::raw(format!("{}  ", t::grouped(v))));
        }
        out.append(Block::of(wrap(&row, width)));
    }
    (out, points)
}

/// A bar `long` cells long, to an eighth of one.
fn across(long: f64, style: Style) -> Span<'static> {
    let eighths = (long.max(0.0) * 8.0).round() as usize;
    // What isn't nothing shows.
    let eighths = if long > 0.0 { eighths.max(1) } else { 0 };
    Span::styled(
        format!("{}{}", "█".repeat(eighths / 8), ACROSS[eighths % 8]),
        style,
    )
}

/// One bar a row.
fn bars(labels: &[String], series: &[Series], points: usize, width: usize, stacked: bool) -> Block {
    let total = |i: usize| series.iter().filter_map(|s| s.at(i)).sum::<f64>();
    let sums = |i: usize, up: bool| {
        series
            .iter()
            .filter_map(|s| s.at(i))
            .filter(|v| (*v > 0.0) == up)
            .sum::<f64>()
    };
    let (mut low, mut high) = (0.0f64, 0.0f64);
    for i in 0..points {
        if stacked {
            (low, high) = (low.min(sums(i, false)), high.max(sums(i, true)));
        } else {
            for v in series.iter().filter_map(|s| s.at(i)) {
                (low, high) = (low.min(v), high.max(v));
            }
        }
    }
    let figures = |v: f64| t::grouped(v);
    let value_width = (0..points)
        .flat_map(|i| match stacked {
            true => vec![figures(total(i)).width()],
            false => series
                .iter()
                .filter_map(|s| s.at(i))
                .map(|v| figures(v).width())
                .collect(),
        })
        .max()
        .unwrap_or(0);
    let longest = labels
        .iter()
        .map(|l| spans_width(&rich(l, Style::new())))
        .max()
        .unwrap_or(0);
    let label_width = longest.min(width * 2 / 5);
    let track = width.saturating_sub(label_width + value_width + 3);
    if track < 4 {
        // No room to draw one: the figures themselves.
        let mut out = Block::default();
        for i in 0..points {
            let values: Vec<String> = series.iter().filter_map(|s| s.at(i)).map(figures).collect();
            let label = labels.get(i).map_or("", |l| l);
            out.append(para(
                &format!("{label}: {}", values.join(", ")),
                width,
                Style::new(),
            ));
        }
        return out;
    }
    let span = if high > low { high - low } else { 1.0 };
    let scale = |v: f64| v.abs() / span * track as f64;
    // Bars start where zero is, which is the left edge unless some go below it.
    let zero = scale(low).round() as usize;
    let draw = |parts: Vec<(f64, Style)>| -> Row {
        let below: f64 = parts.iter().filter(|p| p.0 < 0.0).map(|p| scale(p.0)).sum();
        let mut row = vec![Span::raw(
            " ".repeat(zero.saturating_sub(below.round() as usize)),
        )];
        for (v, style) in parts.iter().filter(|p| p.0 < 0.0) {
            row.push(Span::styled("█".repeat(scale(*v).round() as usize), *style));
        }
        let up: Vec<_> = parts.iter().filter(|p| p.0 > 0.0).collect();
        for (i, (v, style)) in up.iter().enumerate() {
            row.push(if i + 1 == up.len() {
                across(scale(*v), *style)
            } else {
                // Whole cells within a stack, so that its parts meet.
                Span::styled("█".repeat(scale(*v).round() as usize), *style)
            });
        }
        row
    };
    let mut out = Block::default();
    for i in 0..points {
        let rows: Vec<(Row, String)> = if stacked {
            let parts = series.iter().filter_map(|s| Some((s.at(i)?, s.style)));
            vec![(draw(parts.collect()), figures(total(i)))]
        } else {
            series
                .iter()
                .map(|s| match s.at(i) {
                    Some(v) => (draw(vec![(v, s.style)]), figures(v)),
                    None => (Row::new(), "–".into()),
                })
                .collect()
        };
        let label = labels.get(i).map_or("", |l| l);
        let mut bars = Block::default();
        for (mut row, value) in rows {
            row.push(Span::raw(format!(" {value}")));
            bars.push(row);
        }
        out.append(Block::beside(
            vec![
                (para(label, label_width, Style::new()), label_width),
                (bars, width - label_width - 1),
            ],
            1,
        ));
        if !stacked && series.len() > 1 && i + 1 < points {
            out.push(Row::new());
        }
    }
    out
}

/// The axis: a label for the rows that have a tick, as wide as each other.
fn axis(ticks: &[f64], bottom: f64, top: f64, rows: usize) -> Vec<String> {
    let mut out = vec![String::new(); rows];
    for tick in ticks {
        let share = (tick - bottom) / (top - bottom);
        let up = (share * (rows - 1) as f64).round() as usize;
        out[rows - 1 - up.min(rows - 1)] = t::short_num(*tick);
    }
    let width = out.iter().map(|l| l.width()).max().unwrap_or(0);
    out.iter().map(|l| format!("{l:>width$}")).collect()
}

/// Vertical bars; `None` when they wouldn't read as well as rows do.
fn columns(
    labels: &[String],
    series: &[Series],
    points: usize,
    width: usize,
    stacked: bool,
) -> Option<Block> {
    let values = || series.iter().flat_map(|s| s.values.iter().flatten());
    if values().any(|v| *v < 0.0) {
        return None;
    }
    let sum = |i: usize| series.iter().filter_map(|s| s.at(i)).sum::<f64>();
    let max = match stacked {
        true => (0..points).map(sum).fold(0.0, f64::max),
        false => values().copied().fold(0.0, f64::max),
    };
    let (ticks, bottom, top) = t::ticks(0.0, max);
    let axis = axis(&ticks, bottom, top, HEIGHT + 1);
    let axis_width = axis[0].width() + 2;
    let per = if stacked { 1 } else { series.len() };
    let slot = (width.saturating_sub(axis_width) / points).min(14);
    let longest = labels.iter().map(|l| l.width()).max().unwrap_or(0);
    if slot < per + 1 || (points <= 16 && longest >= slot) {
        return None;
    }
    let thick = ((slot - 1) / per).clamp(1, 6);
    let used = thick * per;
    let share = |v: f64| v / (top - bottom) * (HEIGHT * 8) as f64;
    let mut out = Block::default();
    for (line, tick) in axis.iter().enumerate() {
        // The rows from the top, each eight eighths; the first is for the top's figure.
        let under = (HEIGHT - line.min(HEIGHT)) * 8;
        let mut row = vec![
            Span::styled(tick.clone(), DIM),
            Span::styled(if line == HEIGHT { " └" } else { " │" }, DIM),
        ];
        if line == HEIGHT {
            row.push(Span::styled("─".repeat(slot * points), DIM));
            out.push(row);
            break;
        }
        for i in 0..points {
            let left = (slot - used) / 2;
            let mut cell = vec![Span::raw(" ".repeat(left))];
            let tops: Vec<(f64, Style)> = if stacked {
                // From the top down, the part each row is in.
                let mut so_far = 0.0;
                let mut parts = Vec::new();
                for s in series {
                    so_far += s.at(i).unwrap_or(0.0);
                    parts.push((so_far, s.style));
                }
                let middle = under as f64 - 4.0;
                let at = parts.iter().find(|(v, _)| share(*v) > middle);
                let style = at.or(parts.last()).map_or(Style::new(), |p| p.1);
                vec![(so_far, style)]
            } else {
                series
                    .iter()
                    .map(|s| (s.at(i).unwrap_or(0.0), s.style))
                    .collect()
            };
            for (v, style) in tops {
                let eighths = share(v).round().max(if v > 0.0 { 1.0 } else { 0.0 }) as usize;
                let full = eighths as isize - (under as isize - 8);
                let figure = t::short_num(v);
                // Its value sits on the bar, where there's room over it.
                let on_top = full <= 0 && full > -8 && v > 0.0;
                cell.push(if full >= 8 {
                    Span::styled("█".repeat(thick), style)
                } else if full > 0 {
                    Span::styled(UP[full as usize].repeat(thick), style)
                } else if on_top && figure.width() <= thick {
                    Span::styled(format!("{figure:^thick$}"), DIM)
                } else {
                    Span::raw(" ".repeat(thick))
                });
            }
            pad(&mut cell, slot);
            row.extend(cell);
        }
        out.push(row);
    }
    let mut row = vec![Span::raw(" ".repeat(axis_width))];
    // Every label, or as many as have room.
    let every = (longest + 1).div_ceil(slot).max(1);
    for i in (0..points).step_by(every) {
        let room = (slot * every).min(slot * (points - i));
        let label = short(labels.get(i).map_or("", |l| l), room);
        row.push(Span::styled(
            match every {
                1 => format!("{label:^room$}"),
                _ => format!("{label:<room$}"),
            },
            DIM,
        ));
    }
    out.push(row);
    Some(out)
}

/// Lines over the labels, in dots: two across and four down to a character.
fn lines(
    labels: &[String],
    series: &[Series],
    points: usize,
    width: usize,
    filled: bool,
    picked: Option<usize>,
) -> Block {
    let values = || {
        series
            .iter()
            .flat_map(|s| s.values.iter().flatten().copied())
    };
    let (min, max) = values().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let (ticks, bottom, top) = match filled {
        true => t::ticks(min, max),
        false => t::ticks_near(min, max),
    };
    let rows = HEIGHT + 1;
    let axis = axis(&ticks, bottom, top, rows);
    let axis_width = axis[0].width() + 2;
    let cols = width.saturating_sub(axis_width).max(2);
    let (dots_x, dots_y) = (cols * 2, rows * 4);
    let x_of = |i: usize| match points {
        1 => dots_x / 2,
        _ => i * (dots_x - 1) / (points - 1),
    };
    let y_of = |v: f64| {
        let share = (v - bottom) / (top - bottom);
        ((1.0 - share).clamp(0.0, 1.0) * (dots_y - 1) as f64).round() as usize
    };
    let mut cells = vec![(0u8, Style::new()); cols * rows];
    let mut dot = |x: usize, y: usize, style: Style| {
        const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
        if let Some(cell) = cells.get_mut(y / 4 * cols + x / 2) {
            cell.0 |= BITS[y % 4][x % 2];
            cell.1 = style;
        }
    };
    for s in series {
        let mut before: Option<(usize, usize)> = None;
        for i in 0..points {
            let Some(v) = s.at(i) else {
                before = None;
                continue;
            };
            let (x, y) = (x_of(i), y_of(v));
            let (x0, y0) = before.unwrap_or((x, y));
            let long = (x - x0).max(y.abs_diff(y0)).max(1);
            for step in 0..=long {
                let share = step as f64 / long as f64;
                let px = x0 + ((x - x0) as f64 * share).round() as usize;
                let py = (y0 as f64 + (y as f64 - y0 as f64) * share).round() as usize;
                dot(px, py, s.style);
                if filled && px.is_multiple_of(2) {
                    // Sparse dots under the line, so that the line still shows.
                    for under in (py + 1..dots_y).filter(|u| (u + px / 2).is_multiple_of(2)) {
                        dot(px, under, s.style);
                    }
                }
            }
            before = Some((x, y));
        }
    }
    let at = picked.filter(|p| *p < points).map(|p| x_of(p) / 2);
    let mut out = Block::default();
    for (r, tick) in axis.iter().enumerate() {
        let edge = if tick.trim().is_empty() {
            " │"
        } else {
            " ┤"
        };
        let mut row = vec![Span::styled(tick.clone(), DIM), Span::styled(edge, DIM)];
        for c in 0..cols {
            let (bits, style) = cells[r * cols + c];
            row.push(match bits {
                0 if at == Some(c) => Span::styled("┊", DIM),
                0 => Span::raw(" "),
                _ => Span::styled(
                    char::from_u32(0x2800 + bits as u32)
                        .unwrap_or(' ')
                        .to_string(),
                    style,
                ),
            });
        }
        out.push(row);
    }
    // The labels under their points, as many as have room.
    let mut line = String::new();
    for i in 0..points {
        let label = plain(labels.get(i).map_or("", |l| l));
        let w = label.width();
        let middle = x_of(i) / 2;
        let from = middle.saturating_sub(w / 2).min(cols.saturating_sub(w));
        let used = line.width();
        if w > 0 && w <= cols && (used == 0 || from > used) {
            line.push_str(&" ".repeat(from - used));
            line.push_str(&label);
        }
    }
    out.push(vec![
        Span::raw(" ".repeat(axis_width)),
        Span::styled(line, DIM),
    ]);
    out
}

/// Shares of a whole: each one's part of it, as a bar, a percentage and its value.
fn shares(labels: &[String], values: &Series, width: usize) -> Block {
    let value = |i: usize| values.at(i).unwrap_or(0.0).max(0.0);
    let count = values.values.len();
    let total: f64 = (0..count).map(value).sum();
    if total <= 0.0 {
        return Block::default();
    }
    let longest = labels.iter().map(|l| l.width()).max().unwrap_or(0);
    let label_width = longest.min(width * 2 / 5);
    let figures: Vec<String> = (0..count)
        .map(|i| {
            let share = value(i) / total * 100.0;
            let share = match share {
                s if s > 0.0 && s < 1.0 => "<1%".to_string(),
                s => format!("{s:.0}%"),
            };
            format!("{share:>4}  {}", t::grouped(value(i)))
        })
        .collect();
    let most = figures.iter().map(|f| f.width()).max().unwrap_or(0);
    let track = width.saturating_sub(label_width + most + 4).min(40);
    let mut out = Block::default();
    for (i, figure) in figures.iter().enumerate() {
        let style = colour("", i);
        let mut row = vec![across(value(i) / total * track as f64, style)];
        pad(&mut row, track);
        row.push(Span::raw(format!(" {figure}")));
        let label = para(labels.get(i).map_or("", |l| l), label_width, Style::new());
        out.append(
            Block::beside(
                vec![
                    (label, label_width),
                    (Block::of(vec![row]), width.saturating_sub(label_width + 3)),
                ],
                1,
            )
            .indent(Span::styled("■ ", style), Span::raw("  ")),
        );
    }
    out
}
