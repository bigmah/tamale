//! GitHub's markdown, for the preview of a pull request (see `pr.rs`): a description read
//! the way GitHub reads one and drawn as the elements GitHub draws. That's CommonMark with
//! GitHub's additions (tables, task lists, strikethrough, footnotes, `> [!NOTE]` alerts), a
//! new line kept as a line break as in every issue and pull request, the HTML GitHub lets
//! through (`<details>`, `<kbd>`, `<img>`, `<br>`, …) and none of the rest, comments left
//! out, and `@mentions`, `#123` and bare addresses made links.
//!
//! The text becomes a tree of known elements ([`parse`]), which is drawn element by element
//! ([`view`]): nothing it holds is handed to the page as HTML, so nothing in it can run.

use dioxus::prelude::*;
use openui::pr::{self, Piece};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

/// An element of a description, with the few attributes GitHub keeps.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct El {
    pub tag: &'static str,
    pub class: &'static str,
    /// A link's address, when it's one that may be followed.
    pub href: Option<String>,
    /// A picture's address (https only).
    pub src: Option<String>,
    pub alt: String,
    pub title: Option<String>,
    pub align: Option<&'static str>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// `<details open>`.
    pub open: bool,
    /// A task's box, ticked.
    pub checked: bool,
    /// Where an ordered list starts, when it isn't 1.
    pub start: Option<u64>,
    /// A code block's language.
    pub lang: String,
    pub kids: Vec<Md>,
}

// Nearly every node is an element, so boxing them would only add a step to each.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Debug)]
pub enum Md {
    Text(String),
    El(El),
}

/// A description, read.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Doc {
    pub nodes: Vec<Md>,
    /// Everyone it mentions outside code, in order, once each: who GitHub would notify.
    pub mentions: Vec<String>,
}

/// The HTML elements GitHub leaves in a description, as the element each is drawn as.
const ALLOWED: &[(&str, &str)] = &[
    ("a", "a"),
    ("b", "b"),
    ("blockquote", "blockquote"),
    ("br", "br"),
    ("code", "code"),
    ("dd", "dd"),
    ("del", "del"),
    ("details", "details"),
    ("div", "div"),
    ("dl", "dl"),
    ("dt", "dt"),
    ("em", "em"),
    ("h1", "h1"),
    ("h2", "h2"),
    ("h3", "h3"),
    ("h4", "h4"),
    ("h5", "h5"),
    ("h6", "h6"),
    ("hr", "hr"),
    ("i", "i"),
    ("img", "img"),
    ("ins", "ins"),
    ("kbd", "kbd"),
    ("li", "li"),
    ("ol", "ol"),
    ("p", "p"),
    ("pre", "pre"),
    ("q", "q"),
    ("s", "s"),
    ("samp", "samp"),
    ("span", "span"),
    ("strike", "s"),
    ("strong", "strong"),
    ("sub", "sub"),
    ("summary", "summary"),
    ("sup", "sup"),
    ("table", "table"),
    ("tbody", "tbody"),
    ("td", "td"),
    ("tfoot", "tfoot"),
    ("th", "th"),
    ("thead", "thead"),
    ("tr", "tr"),
    ("tt", "code"),
    ("u", "u"),
    ("ul", "ul"),
    ("var", "var"),
];

/// Elements with nothing inside.
const VOID: &[&str] = &["br", "hr", "img", "input"];

/// What GitHub shows as the text it was written as, rather than dropping the tag.
const SHOWN_AS_TEXT: &[&str] = &[
    "title",
    "textarea",
    "style",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "script",
    "plaintext",
];

/// Inside these, text is as written: nothing in it becomes a link.
const QUIET: &[&str] = &["a", "code", "pre", "kbd", "samp", "img"];

/// An element being filled. One markdown opened is closed by markdown; one HTML opened
/// (or one that goes with its parent, like a table's body) is closed by its tag, or with
/// whatever markdown it's inside.
struct Open {
    el: El,
    md: bool,
}

#[derive(Default)]
struct Builder<'a> {
    repo: Option<&'a str>,
    stack: Vec<Open>,
    doc: Doc,
    /// An HTML block's lines so far: read whole, since a comment may span them.
    html: Option<String>,
    aligns: Vec<Alignment>,
    column: usize,
    in_head: bool,
}

/// `markdown` as GitHub draws a description. `repo` (`owner/name`) is where `#123` leads.
pub fn parse(markdown: &str, repo: Option<&str>) -> Doc {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut b = Builder {
        repo: repo.filter(|r| pr::is_repo(r)),
        ..Builder::default()
    };
    for event in Parser::new_ext(markdown, options) {
        b.event(event);
    }
    while let Some(open) = b.stack.pop() {
        b.append(Md::El(open.el));
    }
    b.doc
}

fn el(tag: &'static str) -> El {
    El {
        tag,
        ..El::default()
    }
}

fn text_of(nodes: &[Md], out: &mut String) {
    for n in nodes {
        match n {
            Md::Text(t) => out.push_str(t),
            Md::El(e) if e.tag == "br" => out.push('\n'),
            Md::El(e) if e.tag == "img" => out.push_str(&e.alt),
            Md::El(e) => text_of(&e.kids, out),
        }
    }
}

impl Builder<'_> {
    fn append(&mut self, node: Md) {
        let into = match self.stack.last_mut() {
            Some(open) => &mut open.el.kids,
            None => &mut self.doc.nodes,
        };
        // Text beside text is one text.
        if let (Md::Text(more), Some(Md::Text(last))) = (&node, into.last_mut()) {
            last.push_str(more);
            return;
        }
        into.push(node);
    }

    fn open(&mut self, el: El, md: bool) {
        self.stack.push(Open { el, md });
    }

    /// Ends the markdown element that's open, and with it whatever HTML was left open
    /// inside it.
    fn close(&mut self) -> Option<El> {
        while let Some(open) = self.stack.pop() {
            if open.md {
                return Some(open.el);
            }
            self.append(Md::El(open.el));
        }
        None
    }

    /// Ends the HTML element `tag`, if one is open in the markdown element we're in.
    fn close_html(&mut self, tag: &str) {
        let Some(at) = self.stack.iter().rposition(|o| o.md || o.el.tag == tag) else {
            return;
        };
        if self.stack[at].md {
            return;
        }
        while self.stack.len() > at {
            let open = self.stack.pop().unwrap();
            self.append(Md::El(open.el));
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(TagEnd::HtmlBlock) => {
                if let Some(html) = self.html.take() {
                    self.html_text(&html);
                }
            }
            Event::End(TagEnd::Image) => {
                if let Some(mut img) = self.close() {
                    let mut alt = String::new();
                    text_of(&img.kids, &mut alt);
                    img.kids.clear();
                    img.alt = alt;
                    self.picture(img);
                }
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(head) = self.close() {
                    self.append(Md::El(head));
                }
                self.in_head = false;
                self.open(el("tbody"), false);
            }
            Event::End(_) => {
                if let Some(done) = self.close() {
                    self.append(Md::El(done));
                }
            }
            Event::Text(t) => self.text(&t),
            Event::Code(c) | Event::InlineMath(c) | Event::DisplayMath(c) => {
                let mut code = el("code");
                code.kids.push(Md::Text(c.to_string()));
                self.append(Md::El(code));
            }
            Event::Html(h) => match &mut self.html {
                Some(block) => block.push_str(&h),
                None => self.html_text(&h),
            },
            Event::InlineHtml(h) => self.html_text(&h),
            Event::FootnoteReference(name) => {
                let mut sup = el("sup");
                sup.kids.push(Md::Text(format!("[{name}]")));
                self.append(Md::El(sup));
            }
            // In a pull request, as in an issue, a new line is a line break.
            Event::SoftBreak | Event::HardBreak => self.append(Md::El(el("br"))),
            Event::Rule => self.append(Md::El(el("hr"))),
            Event::TaskListMarker(checked) => {
                if let Some(item) = self.stack.iter_mut().rev().find(|o| o.el.tag == "li") {
                    item.el.class = "task-list-item";
                }
                self.append(Md::El(El {
                    checked,
                    ..el("input")
                }));
            }
        }
    }

    fn start(&mut self, tag: Tag) {
        let opened = match tag {
            Tag::Paragraph => el("p"),
            Tag::Heading { level, .. } => el(match level {
                HeadingLevel::H1 => "h1",
                HeadingLevel::H2 => "h2",
                HeadingLevel::H3 => "h3",
                HeadingLevel::H4 => "h4",
                HeadingLevel::H5 => "h5",
                HeadingLevel::H6 => "h6",
            }),
            Tag::BlockQuote(None) => el("blockquote"),
            Tag::BlockQuote(Some(kind)) => {
                let (class, name) = match kind {
                    BlockQuoteKind::Note => ("gh-alert note", "Note"),
                    BlockQuoteKind::Tip => ("gh-alert tip", "Tip"),
                    BlockQuoteKind::Important => ("gh-alert important", "Important"),
                    BlockQuoteKind::Warning => ("gh-alert warning", "Warning"),
                    BlockQuoteKind::Caution => ("gh-alert caution", "Caution"),
                };
                let mut title = El {
                    class: "gh-alert-title",
                    ..el("p")
                };
                title.kids.push(Md::Text(name.into()));
                El {
                    class,
                    kids: vec![Md::El(title)],
                    ..el("div")
                }
            }
            Tag::CodeBlock(kind) => El {
                lang: match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split(|c: char| c.is_whitespace() || c == ',')
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                    CodeBlockKind::Indented => String::new(),
                },
                ..el("pre")
            },
            Tag::HtmlBlock => {
                self.html = Some(String::new());
                return;
            }
            Tag::List(None) => el("ul"),
            Tag::List(Some(start)) => El {
                start: Some(start).filter(|s| *s != 1),
                ..el("ol")
            },
            Tag::Item => el("li"),
            Tag::FootnoteDefinition(name) => {
                let mut sup = el("sup");
                sup.kids.push(Md::Text(format!("[{name}]")));
                El {
                    class: "gh-footnote",
                    kids: vec![Md::El(sup)],
                    ..el("div")
                }
            }
            Tag::Table(aligns) => {
                self.aligns = aligns;
                el("table")
            }
            Tag::TableHead => {
                self.in_head = true;
                self.column = 0;
                self.open(el("thead"), true);
                self.open(el("tr"), false);
                return;
            }
            Tag::TableRow => {
                self.column = 0;
                el("tr")
            }
            Tag::TableCell => {
                let align = match self.aligns.get(self.column) {
                    Some(Alignment::Left) => Some("left"),
                    Some(Alignment::Center) => Some("center"),
                    Some(Alignment::Right) => Some("right"),
                    _ => None,
                };
                self.column += 1;
                El {
                    align,
                    ..el(if self.in_head { "th" } else { "td" })
                }
            }
            Tag::Emphasis => el("em"),
            Tag::Strong => el("strong"),
            Tag::Strikethrough => el("del"),
            Tag::Superscript => el("sup"),
            Tag::Subscript => el("sub"),
            Tag::Link {
                dest_url, title, ..
            } => El {
                href: Some(dest_url.to_string()).filter(|u| openui::text::safe_url(u)),
                title: Some(title.to_string()).filter(|t| !t.is_empty()),
                ..el("a")
            },
            Tag::Image {
                dest_url, title, ..
            } => El {
                src: Some(dest_url.trim().to_string()).filter(|u| u.starts_with("https://")),
                title: Some(title.to_string()).filter(|t| !t.is_empty()),
                ..el("img")
            },
            Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::MetadataBlock(_) => el("div"),
        };
        self.open(opened, true);
    }

    /// A picture where it can be shown, and what it's called where it can't (a path in the
    /// repository, which only GitHub can find).
    fn picture(&mut self, img: El) {
        if img.src.is_some() {
            self.append(Md::El(img));
        } else if !img.alt.is_empty() {
            self.append(Md::Text(img.alt));
        }
    }

    /// Running text: with what GitHub links in it as links, unless it's code's or a link's.
    fn text(&mut self, text: &str) {
        if self.stack.iter().any(|o| QUIET.contains(&o.el.tag)) {
            self.append(Md::Text(text.to_string()));
            return;
        }
        for piece in pr::pieces(text) {
            match piece {
                Piece::Text(t) => self.append(Md::Text(t)),
                Piece::Mention(who) => {
                    if !self.doc.mentions.contains(&who) {
                        self.doc.mentions.push(who.clone());
                    }
                    self.append(Md::El(El {
                        class: "gh-mention",
                        href: Some(format!("https://github.com/{who}")),
                        kids: vec![Md::Text(format!("@{who}"))],
                        ..el("a")
                    }));
                }
                Piece::Issue(number) => self.append(Md::El(El {
                    href: self
                        .repo
                        .map(|repo| format!("https://github.com/{repo}/issues/{number}")),
                    kids: vec![Md::Text(format!("#{number}"))],
                    ..el("a")
                })),
                Piece::Url(url) => self.append(Md::El(El {
                    href: Some(url.clone()),
                    kids: vec![Md::Text(url)],
                    ..el("a")
                })),
            }
        }
    }

    /// HTML as it was written: the elements GitHub keeps, the text between them, and
    /// nothing of comments or of any other tag.
    fn html_text(&mut self, html: &str) {
        let mut rest = html;
        while !rest.is_empty() {
            let Some(at) = rest.find('<') else {
                self.html_words(rest);
                break;
            };
            self.html_words(&rest[..at]);
            rest = &rest[at..];
            if rest.starts_with("<!--") {
                rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
                continue;
            }
            match read_tag(rest) {
                Some((tag, len)) => {
                    self.html_tag(tag, &rest[..len]);
                    rest = &rest[len..];
                }
                None => {
                    self.append(Md::Text("<".into()));
                    rest = &rest[1..];
                }
            }
        }
    }

    /// The text between two tags. The line breaks that only lay the HTML out aren't text.
    fn html_words(&mut self, raw: &str) {
        if raw.is_empty() || (raw.trim().is_empty() && raw.contains('\n')) {
            return;
        }
        let in_pre = self.stack.last().is_some_and(|o| o.el.tag == "pre");
        let text = unescape(raw);
        if in_pre {
            self.append(Md::Text(text));
        } else {
            self.text(&text);
        }
    }

    fn html_tag(&mut self, tag: HtmlTag, source: &str) {
        let name = tag.name.to_ascii_lowercase();
        if SHOWN_AS_TEXT.contains(&name.as_str()) {
            self.append(Md::Text(source.to_string()));
            return;
        }
        let Some((_, drawn)) = ALLOWED.iter().find(|(n, _)| *n == name) else {
            return;
        };
        if tag.close {
            if !VOID.contains(drawn) {
                self.close_html(drawn);
            }
            return;
        }
        let mut new = el(drawn);
        for (key, value) in tag.attrs {
            let value = unescape(value.trim());
            match key.to_ascii_lowercase().as_str() {
                "href" if *drawn == "a" => {
                    new.href = Some(value).filter(|u| openui::text::safe_url(u));
                }
                "src" if *drawn == "img" => {
                    new.src = Some(value).filter(|u| u.starts_with("https://"));
                }
                "alt" => new.alt = value,
                "title" => new.title = Some(value).filter(|t| !t.is_empty()),
                "align" => {
                    new.align = match value.to_ascii_lowercase().as_str() {
                        "left" => Some("left"),
                        "center" => Some("center"),
                        "right" => Some("right"),
                        _ => None,
                    }
                }
                "open" if *drawn == "details" => new.open = true,
                "width" => new.width = value.trim_end_matches("px").parse().ok(),
                "height" => new.height = value.trim_end_matches("px").parse().ok(),
                _ => {}
            }
        }
        match *drawn {
            "img" => self.picture(new),
            tag if VOID.contains(&tag) => self.append(Md::El(new)),
            _ => self.open(new, false),
        }
    }
}

/// A tag as it was written.
struct HtmlTag<'a> {
    name: &'a str,
    close: bool,
    attrs: Vec<(&'a str, &'a str)>,
}

/// The tag `s` starts with (`<name attr="value">`, `</name>`), and how long it is.
fn read_tag(s: &str) -> Option<(HtmlTag<'_>, usize)> {
    let close = s[1..].starts_with('/');
    let mut at = if close { 2 } else { 1 };
    let name_len = s[at..]
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(s.len() - at);
    let name = &s[at..at + name_len];
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    at += name_len;
    let mut attrs = Vec::new();
    loop {
        at += s[at..].len() - s[at..].trim_start().len();
        let rest = &s[at..];
        if rest.starts_with('>') {
            return Some((HtmlTag { name, close, attrs }, at + 1));
        }
        if rest.starts_with("/>") {
            return Some((HtmlTag { name, close, attrs }, at + 2));
        }
        let key_len = rest.find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))?;
        if key_len == 0 {
            // A stray `/`.
            at += 1;
            if rest.is_empty() {
                return None;
            }
            continue;
        }
        let key = &rest[..key_len];
        at += key_len;
        at += s[at..].len() - s[at..].trim_start().len();
        let mut value = "";
        if let Some(after) = s[at..].strip_prefix('=') {
            at += 1 + (after.len() - after.trim_start().len());
            let rest = &s[at..];
            match rest.chars().next()? {
                quote @ ('"' | '\'') => {
                    let end = rest[1..].find(quote)?;
                    value = &rest[1..1 + end];
                    at += end + 2;
                }
                _ => {
                    let end = rest.find(|c: char| c.is_whitespace() || c == '>')?;
                    value = &rest[..end];
                    at += end;
                }
            }
        }
        attrs.push((key, value));
    }
}

/// HTML's text with the entities a description is likely to use read.
fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest
            .char_indices()
            .take(10)
            .find(|(_, c)| *c == ';')
            .map(|(end, _)| &rest[1..end]);
        let read = entity.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            e => {
                let code = e.strip_prefix('#')?;
                let n = match code.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => code.parse().ok()?,
                };
                char::from_u32(n)
            }
        });
        match (read, entity) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Puts a link to each picture in its place, or its name where it's in a link already
/// (`linked`), as a badge is.
pub fn without_pictures(nodes: &mut [Md], linked: bool) {
    for node in nodes {
        let Md::El(e) = node else { continue };
        if e.tag != "img" {
            without_pictures(&mut e.kids, linked || e.tag == "a");
            continue;
        }
        let name = match e.alt.trim() {
            "" => "Picture".to_string(),
            alt => alt.to_string(),
        };
        *node = match (&e.src, linked) {
            (Some(src), false) => Md::El(El {
                href: Some(src.clone()),
                title: Some("Open the picture".into()),
                kids: vec![Md::Text(format!("{name} ↗"))],
                ..el("a")
            }),
            _ => Md::Text(name),
        };
    }
}

// ---------------------------------------------------------------- drawing

/// The description's elements, drawn.
pub fn view(nodes: &[Md]) -> Element {
    rsx! {
        for n in nodes.iter() {
            {node(n)}
        }
    }
}

fn node(n: &Md) -> Element {
    let e = match n {
        Md::Text(t) => return rsx! { "{t}" },
        Md::El(e) => e,
    };
    let class = (!e.class.is_empty()).then_some(e.class);
    let style = e.align.map(|a| format!("text-align: {a}"));
    let title = e.title.clone();
    let kids = view(&e.kids);
    macro_rules! plain {
        ($tag:ident) => {
            rsx! { $tag { class, style, title, {kids} } }
        };
    }
    match e.tag {
        "p" => plain!(p),
        "h1" => plain!(h1),
        "h2" => plain!(h2),
        "h3" => plain!(h3),
        "h4" => plain!(h4),
        "h5" => plain!(h5),
        "h6" => plain!(h6),
        "ul" => plain!(ul),
        "li" => plain!(li),
        "blockquote" => plain!(blockquote),
        "table" => rsx! { div { class: "gh-table", table { {kids} } } },
        "thead" => plain!(thead),
        "tbody" => plain!(tbody),
        "tfoot" => plain!(tfoot),
        "tr" => plain!(tr),
        "th" => plain!(th),
        "td" => plain!(td),
        "em" => plain!(em),
        "i" => plain!(i),
        "strong" => plain!(strong),
        "b" => plain!(b),
        "u" => plain!(u),
        "del" => plain!(del),
        "ins" => plain!(ins),
        "s" => plain!(s),
        "q" => plain!(q),
        "sub" => plain!(sub),
        "sup" => plain!(sup),
        "kbd" => plain!(kbd),
        "samp" => plain!(samp),
        "var" => plain!(var),
        "code" => plain!(code),
        "div" => plain!(div),
        "span" => plain!(span),
        "summary" => plain!(summary),
        "dl" => plain!(dl),
        "dt" => plain!(dt),
        "dd" => plain!(dd),
        "ol" => {
            let start = e.start.map(|s| s.to_string());
            rsx! { ol { class, start, {kids} } }
        }
        "a" => {
            let href = e.href.clone();
            rsx! { a { class, href, title, target: "_blank", rel: "noopener noreferrer", {kids} } }
        }
        "img" => {
            let (src, alt) = (e.src.clone(), e.alt.clone());
            let width = e.width.map(|w| w.to_string());
            let height = e.height.map(|h| h.to_string());
            rsx! { img { src, alt, title, width, height, loading: "lazy", referrerpolicy: "no-referrer" } }
        }
        "br" => rsx! { br {} },
        "hr" => rsx! { hr {} },
        "input" => {
            rsx! { input { r#type: "checkbox", class: "gh-task", checked: e.checked, disabled: true } }
        }
        "details" => rsx! { details { open: e.open, {kids} } },
        "pre" => {
            let mut code = String::new();
            text_of(&e.kids, &mut code);
            let lines = openui::code::highlight(&e.lang, code.trim_end_matches('\n'));
            rsx! {
                pre { code {
                    for (i, runs) in lines.into_iter().enumerate() {
                        if i > 0 { "\n" }
                        {super::code_runs(runs)}
                    }
                } }
            }
        }
        _ => kids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tree as a line of HTML-like text, to compare by eye.
    fn show(nodes: &[Md]) -> String {
        let mut out = String::new();
        for n in nodes {
            match n {
                Md::Text(t) => out.push_str(t),
                Md::El(e) => {
                    out.push_str(&format!("<{}", e.tag));
                    if !e.class.is_empty() {
                        out.push_str(&format!(" .{}", e.class));
                    }
                    if let Some(h) = &e.href {
                        out.push_str(&format!(" href={h}"));
                    }
                    if let Some(s) = &e.src {
                        out.push_str(&format!(" src={s} alt={}", e.alt));
                    }
                    if let Some(a) = e.align {
                        out.push_str(&format!(" align={a}"));
                    }
                    if e.open {
                        out.push_str(" open");
                    }
                    if e.checked {
                        out.push_str(" checked");
                    }
                    if !e.lang.is_empty() {
                        out.push_str(&format!(" lang={}", e.lang));
                    }
                    out.push('>');
                    if !VOID.contains(&e.tag) {
                        out.push_str(&show(&e.kids));
                        out.push_str(&format!("</{}>", e.tag));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn a_picture_can_be_a_link_to_itself() {
        let mut nodes = parse(
            "![The graph](https://x.dev/a.png) [![ci](https://x.dev/b.svg)](https://x.dev)",
            None,
        )
        .nodes;
        without_pictures(&mut nodes, false);
        assert_eq!(
            show(&nodes),
            "<p><a href=https://x.dev/a.png>The graph ↗</a> <a href=https://x.dev>ci</a></p>"
        );
    }

    fn drawn(md: &str) -> String {
        show(&parse(md, Some("acme/api")).nodes)
    }

    #[test]
    fn a_description_reads_as_github_reads_it() {
        assert_eq!(
            drawn("## Summary\nFirst line\nsecond line\n\n- [x] done\n- [ ] todo"),
            "<h2>Summary</h2><p>First line<br>second line</p>\
             <ul><li .task-list-item><input checked>done</li><li .task-list-item><input>todo</li></ul>"
        );
        assert_eq!(
            drawn("| File | Lines |\n| :-- | --: |\n| `a.rs` | ~~12~~ 9 |"),
            "<table><thead><tr><th align=left>File</th><th align=right>Lines</th></tr></thead>\
             <tbody><tr><td align=left><code>a.rs</code></td><td align=right><del>12</del> 9</td></tr></tbody></table>"
        );
        assert_eq!(
            drawn("> [!WARNING]\n> Breaks the API.\n\n```rust\nfn x() {}\n```"),
            "<div .gh-alert warning><p .gh-alert-title>Warning</p><p>Breaks the API.</p></div>\
             <pre lang=rust>fn x() {}\n</pre>"
        );
    }

    #[test]
    fn mentions_issues_and_addresses_are_links_outside_code() {
        let doc = parse(
            "Fixes #41, thanks @octo-cat and @octo-cat. See https://example.com/x.\n\n`@not-me #7` and [@linked](https://x.y)",
            Some("acme/api"),
        );
        assert_eq!(doc.mentions, ["octo-cat"]);
        assert_eq!(
            show(&doc.nodes),
            "<p>Fixes <a href=https://github.com/acme/api/issues/41>#41</a>, thanks \
             <a .gh-mention href=https://github.com/octo-cat>@octo-cat</a> and \
             <a .gh-mention href=https://github.com/octo-cat>@octo-cat</a>. See \
             <a href=https://example.com/x>https://example.com/x</a>.</p>\
             <p><code>@not-me #7</code> and <a href=https://x.y>@linked</a></p>"
        );
        // Without a repository an issue's number has nowhere to lead.
        assert_eq!(show(&parse("#3", None).nodes), "<p><a>#3</a></p>");
    }

    #[test]
    fn the_html_github_keeps_is_kept_and_the_rest_is_not() {
        assert_eq!(
            drawn(
                "<details open>\n<summary>Logs &amp; more</summary>\n\n**bold** text\n\n</details>\n\nAfter"
            ),
            "<details open><summary>Logs & more</summary><p><strong>bold</strong> text</p></details><p>After</p>"
        );
        // A template's comment isn't shown, whatever it spans.
        assert_eq!(
            drawn("<!--\nDescribe your change\n-->\n\nReal text <!-- inline --> here"),
            "<p>Real text  here</p>"
        );
        // Scripts are shown as the text they are; unknown tags go, their text stays; and
        // nothing an element isn't allowed is kept.
        assert_eq!(
            drawn("Press <kbd>⌘</kbd>+<kbd>K</kbd><br>then <blink onclick=\"x()\">wait</blink>"),
            "<p>Press <kbd>⌘</kbd>+<kbd>K</kbd><br>then wait</p>"
        );
        assert_eq!(
            drawn("<script>alert(1)</script>"),
            "<script>alert(1)</script>"
        );
        assert!(matches!(
            &parse("<script>alert(1)</script>", None).nodes[0],
            Md::Text(_)
        ));
        assert_eq!(
            drawn("<a href=\"javascript:alert(1)\" onclick=\"x()\">x</a> [y](javascript:alert(1))"),
            "<p><a>x</a> <a>y</a></p>"
        );
        // An element left open ends with the paragraph it's in.
        assert_eq!(
            drawn("a <b>bold\n\nnext"),
            "<p>a <b>bold</b></p><p>next</p>"
        );
        assert_eq!(
            drawn("1 < 2 and </nope>"),
            "<p>1 &lt; 2 and </p>".replace("&lt;", "<")
        );
    }

    #[test]
    fn pictures_come_from_https_and_are_named_otherwise() {
        assert_eq!(
            drawn("![The **new** page](https://example.com/a.png) ![Local](docs/a.png)"),
            "<p><img src=https://example.com/a.png alt=The new page> Local</p>"
        );
        let doc = parse(
            "<img src=\"https://example.com/a.png\" width=\"320\" alt=\"A\">",
            None,
        );
        assert!(
            matches!(&doc.nodes[0], Md::El(e) if e.tag == "img" && e.width == Some(320) && e.alt == "A"),
            "{:?}",
            doc.nodes
        );
    }

    #[test]
    fn tags_are_read_as_written() {
        let (tag, len) = read_tag("<img src='a b' width=3 hidden/> x").unwrap();
        assert_eq!((tag.name, tag.close, len), ("img", false, 31));
        assert_eq!(tag.attrs, [("src", "a b"), ("width", "3"), ("hidden", "")]);
        assert!(read_tag("</details>").unwrap().0.close);
        assert!(read_tag("< 2").is_none() && read_tag("<a href=\"x").is_none());
        assert_eq!(
            unescape("a &lt;b&gt; &#8594; &#x2192; &bogus; &"),
            "a <b> → → &bogus; &"
        );
    }
}
