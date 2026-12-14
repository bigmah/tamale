//! What a pull request's text does on GitHub beyond its markdown, for the preview of one
//! (`PullRequest`, drawn in `openui/dioxus`): the people it mentions, who GitHub tells, the
//! issues and addresses it turns into links, the emoji it names, and the lines that credit
//! a tool, which a reader wants pointed out before the pull request is opened.

/// A piece of running text, as GitHub reads it.
#[derive(Clone, PartialEq, Debug)]
pub enum Piece {
    Text(String),
    /// `@login` or `@org/team`, without the `@`: GitHub links it and notifies them.
    Mention(String),
    /// `#123`: an issue or a pull request of the same repository.
    Issue(String),
    /// A bare `https://…` address, which GitHub makes a link.
    Url(String),
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `text` cut where GitHub would link something, with `:shortcodes:` as their emoji.
/// It's for text outside code and outside a link, which GitHub leaves as it is.
pub fn pieces(text: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut prev: Option<char> = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        // Nothing starts in the middle of a word (`me@example.com`, `a#1`).
        let boundary = !prev.is_some_and(|p| word(p) || p == '/' || p == '@');
        let found: Option<(Piece, usize)> = match c {
            '@' if boundary => mention(&rest[1..])
                .map(|len| (Piece::Mention(rest[1..1 + len].to_string()), len + 1)),
            '#' if boundary => {
                let digits = rest[1..].chars().take_while(char::is_ascii_digit).count();
                let after = rest[1 + digits..].chars().next();
                (digits > 0 && !after.is_some_and(word))
                    .then(|| (Piece::Issue(rest[1..1 + digits].to_string()), digits + 1))
            }
            'h' if boundary && (rest.starts_with("https://") || rest.starts_with("http://")) => {
                let len = url_len(rest);
                (len > rest.find("://").unwrap_or(0) + 3)
                    .then(|| (Piece::Url(rest[..len].to_string()), len))
            }
            ':' => emoji_at(rest).map(|(e, len)| (Piece::Text(e.to_string()), len)),
            _ => None,
        };
        match found {
            Some((Piece::Text(t), len)) => {
                plain.push_str(&t);
                prev = rest[..len].chars().last();
                rest = &rest[len..];
            }
            Some((piece, len)) => {
                if !plain.is_empty() {
                    out.push(Piece::Text(std::mem::take(&mut plain)));
                }
                out.push(piece);
                prev = rest[..len].chars().last();
                rest = &rest[len..];
            }
            None => {
                plain.push(c);
                prev = Some(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    if !plain.is_empty() {
        out.push(Piece::Text(plain));
    }
    out
}

/// How long the login (or `org/team`) `s` starts with is, when it's one: letters, digits
/// and single hyphens, at most 39, not followed by more of a word.
fn mention(s: &str) -> Option<usize> {
    fn name(s: &str, team: bool) -> usize {
        let mut len = 0;
        let mut last = '-';
        for c in s.chars() {
            let ok = c.is_ascii_alphanumeric() || (c == '-' && last != '-') || (team && c == '_');
            if !ok || len >= 39 {
                break;
            }
            len += 1;
            last = c;
        }
        // A hyphen at the end isn't part of it.
        if len > 0 && last == '-' { len - 1 } else { len }
    }
    let mut len = name(s, false);
    if len == 0 {
        return None;
    }
    if let Some(team) = s[len..].strip_prefix('/') {
        let more = name(team, true);
        if more > 0 {
            len += 1 + more;
        }
    }
    let after = s[len..].chars().next();
    (!after.is_some_and(|c| word(c) || c == '-')).then_some(len)
}

/// How much of `s`, which starts with a scheme, is the address: up to white space or a
/// bracket that would close what it's written in, without the punctuation that ends a
/// sentence.
fn url_len(s: &str) -> usize {
    let mut len = s
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`'))
        .unwrap_or(s.len());
    loop {
        let url = &s[..len];
        let Some(last) = url.chars().last() else {
            break;
        };
        let closes = last == ')' && url.matches(')').count() > url.matches('(').count();
        if closes
            || matches!(
                last,
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~'
            )
        {
            len -= last.len_utf8();
        } else {
            break;
        }
    }
    len
}

/// The emoji GitHub draws for the shortcodes a pull request is likely to use.
const EMOJI: &[(&str, &str)] = &[
    ("+1", "👍"),
    ("-1", "👎"),
    ("art", "🎨"),
    ("arrow_down", "⬇️"),
    ("arrow_up", "⬆️"),
    ("books", "📚"),
    ("boom", "💥"),
    ("bug", "🐛"),
    ("bulb", "💡"),
    ("checkered_flag", "🏁"),
    ("clipboard", "📋"),
    ("construction", "🚧"),
    ("exclamation", "❗"),
    ("eyes", "👀"),
    ("fire", "🔥"),
    ("gear", "⚙️"),
    ("hammer", "🔨"),
    ("heart", "❤️"),
    ("heavy_check_mark", "✔️"),
    ("hourglass", "⌛"),
    ("information_source", "ℹ️"),
    ("link", "🔗"),
    ("lock", "🔒"),
    ("mag", "🔍"),
    ("memo", "📝"),
    ("package", "📦"),
    ("pencil", "📝"),
    ("question", "❓"),
    ("recycle", "♻️"),
    ("robot", "🤖"),
    ("rocket", "🚀"),
    ("rotating_light", "🚨"),
    ("sparkles", "✨"),
    ("star", "⭐"),
    ("tada", "🎉"),
    ("test_tube", "🧪"),
    ("thinking", "🤔"),
    ("thumbsdown", "👎"),
    ("thumbsup", "👍"),
    ("warning", "⚠️"),
    ("white_check_mark", "✅"),
    ("wrench", "🔧"),
    ("x", "❌"),
    ("zap", "⚡"),
];

/// The emoji `s` names at its start (`:rocket:`), and how much of `s` that is.
fn emoji_at(s: &str) -> Option<(&'static str, usize)> {
    let end = s[1..].find(':')?;
    let name = &s[1..1 + end];
    let (_, emoji) = EMOJI.iter().find(|(n, _)| *n == name)?;
    Some((emoji, end + 2))
}

/// The lines of a pull request's text that credit a tool for it (a "Generated with…"
/// footer, a `Co-Authored-By` trailer, a robot), as they're written: what a pull request
/// opened in someone's name shouldn't carry.
pub fn credits(text: &str) -> Vec<String> {
    const MARKS: &[&str] = &[
        "co-authored-by:",
        "generated with",
        "generated by",
        "🤖",
        ":robot:",
    ];
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let lower = line.to_lowercase();
        let line = line.trim();
        if MARKS.iter().any(|m| lower.contains(m)) && !out.iter().any(|l| l == line) {
            out.push(line.to_string());
        }
    }
    out
}

/// Whether `repo` reads as `owner/name`.
pub fn is_repo(repo: &str) -> bool {
    let ok = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    matches!(repo.split_once('/'), Some((owner, name)) if ok(owner) && ok(name))
}

/// `text` for a URL's query or path: everything but letters, digits and `-_.~` escaped
/// (and `/`, with `path`).
fn encode(text: &str, path: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (path && b == b'/')
        {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The longest address GitHub's form is asked to open with: past it, servers refuse.
const FORM_URL_MAX: usize = 7000;

/// GitHub's own form for opening this pull request, with its title and body filled in:
/// `https://github.com/<repo>/compare/<base>...<head>?expand=1&…`. None without a
/// repository and a head branch, or when the text is too long for an address. The form
/// only has something to show once the head branch is on GitHub.
pub fn form_url(repo: &str, base: &str, head: &str, title: &str, body: &str) -> Option<String> {
    let (repo, base, head) = (repo.trim(), base.trim(), head.trim());
    if !is_repo(repo) || head.is_empty() {
        return None;
    }
    let range = match base {
        "" => encode(head, true),
        base => format!("{}...{}", encode(base, true), encode(head, true)),
    };
    let url = format!(
        "https://github.com/{repo}/compare/{range}?expand=1&title={}&body={}",
        encode(title, false),
        encode(body, false)
    );
    (url.len() <= FORM_URL_MAX).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<Piece> {
        pieces(text)
    }

    #[test]
    fn mentions_issues_and_addresses_are_found_where_github_links_them() {
        let t = |s: &str| Piece::Text(s.into());
        assert_eq!(
            kinds("cc @octo-cat and @acme/core_team, fixes #12."),
            [
                t("cc "),
                Piece::Mention("octo-cat".into()),
                t(" and "),
                Piece::Mention("acme/core_team".into()),
                t(", fixes "),
                Piece::Issue("12".into()),
                t("."),
            ]
        );
        // Not in the middle of a word, and not what isn't a login or a number.
        assert_eq!(
            kinds("me@example.com a#1 #x @ @-a"),
            [t("me@example.com a#1 #x @ @-a")]
        );
        assert_eq!(kinds("@foo_bar"), [t("@foo_bar")]);
        assert_eq!(kinds("@claude."), [Piece::Mention("claude".into()), t(".")]);
        assert_eq!(
            kinds("See https://example.com/a_(b)?q=1, then (https://x.y/z)."),
            [
                t("See "),
                Piece::Url("https://example.com/a_(b)?q=1".into()),
                t(", then ("),
                Piece::Url("https://x.y/z".into()),
                t(")."),
            ]
        );
        assert_eq!(kinds("https://"), [t("https://")]);
    }

    #[test]
    fn shortcodes_are_their_emoji() {
        assert_eq!(
            pieces("Ship it :rocket: at 10:30 :nope:"),
            [Piece::Text("Ship it 🚀 at 10:30 :nope:".into())]
        );
    }

    #[test]
    fn lines_that_credit_a_tool_are_named() {
        let body = "## Summary\nFaster.\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)\n\nCo-Authored-By: Claude <noreply@anthropic.com>";
        assert_eq!(
            credits(body),
            [
                "🤖 Generated with [Claude Code](https://claude.com/claude-code)",
                "Co-Authored-By: Claude <noreply@anthropic.com>"
            ]
        );
        assert!(credits("Adds the Claude Code backend's login").is_empty());
    }

    #[test]
    fn githubs_form_opens_filled_in() {
        assert_eq!(
            form_url(
                "acme/api",
                "main",
                "fix/rate-limit",
                "Rate limits & tests",
                "## Why\n- a"
            )
            .as_deref(),
            Some(
                "https://github.com/acme/api/compare/main...fix/rate-limit?expand=1&title=Rate%20limits%20%26%20tests&body=%23%23%20Why%0A-%20a"
            )
        );
        assert_eq!(form_url("acme", "main", "x", "t", "b"), None);
        assert_eq!(form_url("acme/api", "main", "", "t", "b"), None);
        assert_eq!(
            form_url("acme/api", "main", "x", "t", &"b".repeat(8000)),
            None
        );
        assert!(is_repo("bigmah/pull.space") && !is_repo("a/b/c") && !is_repo("a b/c"));
    }
}
