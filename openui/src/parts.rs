//! What a renderer needs to know of the components beyond their arguments: what a control
//! writes to, what a form checks and sends, what a diagram's arrows join. Kept here so a page
//! (`openui/dioxus`) and a terminal (tamale's `src/app/artifact`) can't read them differently.

use crate::text as t;
use crate::{Act, Node, Value};

/// The nodes of `list` that are `name`s.
pub fn nodes(list: &Value, name: &str) -> Vec<Node> {
    list.items()
        .into_iter()
        .filter_map(|v| match v {
            Value::Node(n) if n.name == name => Some(n),
            _ => None,
        })
        .collect()
}

/// A figure as a metric or a table shows it: a number's digits grouped from 10,000 up.
pub fn figure(v: &Value) -> String {
    match v {
        Value::Num(n) => t::grouped(*n),
        other => other.text(),
    }
}

/// A chart's value: a missing one is a gap.
pub fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Null => None,
        Value::Str(s) if s.trim().is_empty() => None,
        v => Some(v.num()).filter(|n| n.is_finite()),
    }
}

/// A hunk's header as a reader wants it: where it is, without the counts.
/// `@@ -40,7 +40,9 @@ impl Link {` reads `impl Link {`, or `Line 40` when it names nothing.
pub fn hunk_label(header: &str) -> String {
    let rest = header.trim_start_matches('@').trim();
    let (range, context) = match rest.split_once("@@") {
        Some((range, context)) => (range.trim(), context.trim()),
        None => ("", rest),
    };
    if !context.is_empty() {
        return context.to_string();
    }
    let line = range
        .split_whitespace()
        .find_map(|p| p.strip_prefix('+'))
        .and_then(|p| p.split(',').next())
        .filter(|l| l.parse::<u32>().is_ok());
    match line {
        Some(l) => format!("Line {l}"),
        // A header that names its place in words: `@@ fn read @@`.
        None => range.to_string(),
    }
}

// ---------------------------------------------------------------- actions and forms

/// The steps of an action argument. A string is a message to the agent.
pub fn actions(v: &Value) -> Vec<Act> {
    match v {
        Value::Action(steps) => steps.clone(),
        Value::Str(s) if !s.trim().is_empty() => vec![Act::ToAssistant {
            message: s.clone(),
            context: Value::Null,
        }],
        _ => Vec::new(),
    }
}

/// The variable a control reads and writes: its bound `$variable`, else its name.
pub fn var_of(n: &Node) -> String {
    n.bind("value")
        .map(str::to_string)
        .unwrap_or_else(|| n.str("name"))
}

/// A form, for the buttons that send its values.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct FormInfo {
    pub name: String,
    /// Each field's variable, label and rules.
    pub fields: Vec<(String, String, Value)>,
}

impl FormInfo {
    pub fn read(form: &Node) -> Self {
        let fields = nodes(form.arg("fields"), "FormControl")
            .iter()
            .filter_map(|control| match control.arg("control") {
                Value::Node(c) => Some((var_of(c), control.str("label"), c.arg("rules").clone())),
                _ => None,
            })
            .collect();
        Self {
            name: form.str("name"),
            fields,
        }
    }

    /// Whether every field holds what its rules ask for.
    pub fn valid(&self, state: &crate::State) -> bool {
        self.fields.iter().all(|(key, _, rules)| {
            validate(&state.get(key).cloned().unwrap_or_default(), rules).is_none()
        })
    }
}

/// What an [`Act::ToAssistant`] sends: its message, then the values of the form its button
/// is in and its context, as JSON.
pub fn message(
    message: &str,
    context: &Value,
    form: Option<&FormInfo>,
    state: &crate::State,
) -> String {
    let mut extra: Vec<(String, Value)> = Vec::new();
    if let Some(form) = form {
        let values = form
            .fields
            .iter()
            .map(|(key, _, _)| (key.clone(), state.get(key).cloned().unwrap_or_default()))
            .collect();
        extra.push(("form".into(), Value::Str(form.name.clone())));
        extra.push(("values".into(), Value::Object(values)));
    }
    if !context.is_null() {
        extra.push(("context".into(), context.clone()));
    }
    if extra.is_empty() {
        return message.to_string();
    }
    format!("{message}\n\n{}", Value::Object(extra).json())
}

/// What's wrong with a field's value, if its rules say anything is.
pub fn validate(v: &Value, rules: &Value) -> Option<String> {
    let text = v.text();
    let rule = |name: &str| rules.field(name);
    if rule("required").truthy() && (text.trim().is_empty() || matches!(v, Value::Bool(false))) {
        return Some("Required".into());
    }
    if text.is_empty() {
        return None;
    }
    if rule("email").truthy() {
        let ok = text.split_once('@').is_some_and(|(a, b)| {
            !a.is_empty()
                && !a.contains(char::is_whitespace)
                && b.contains('.')
                && !b.starts_with('.')
                && !b.ends_with('.')
        });
        if !ok {
            return Some("Enter an email address".into());
        }
    }
    if rule("url").truthy() && !t::safe_url(&text) {
        return Some("Enter a link".into());
    }
    let numeric = rule("numeric").truthy() || !rule("min").is_null() || !rule("max").is_null();
    if numeric {
        let Ok(n) = text.trim().parse::<f64>() else {
            return Some("Enter a number".into());
        };
        if !rule("min").is_null() && n < rule("min").num() {
            return Some(format!("At least {}", rule("min").text()));
        }
        if !rule("max").is_null() && n > rule("max").num() {
            return Some(format!("At most {}", rule("max").text()));
        }
    }
    let len = text.chars().count() as f64;
    if !rule("minLength").is_null() && len < rule("minLength").num() {
        return Some(format!("At least {} characters", rule("minLength").text()));
    }
    if !rule("maxLength").is_null() && len > rule("maxLength").num() {
        return Some(format!("At most {} characters", rule("maxLength").text()));
    }
    None
}

/// The right options of a `QuickCheck`, by index: given as numbers, or as they're sometimes
/// given instead, by letter ("B") or by the option's own words.
pub fn right_options(answer: &Value, options: &[String]) -> Vec<usize> {
    answer
        .items()
        .iter()
        .filter_map(|v| match v {
            Value::Num(n) if *n >= 0.0 => Some(*n as usize),
            Value::Str(s) => {
                let s = s.trim();
                let letter = match s.as_bytes() {
                    [c] if c.is_ascii_alphabetic() => {
                        Some((c.to_ascii_uppercase() - b'A') as usize)
                    }
                    _ => None,
                };
                s.parse::<usize>()
                    .ok()
                    .or_else(|| options.iter().position(|o| o.trim() == s))
                    .or(letter)
            }
            _ => None,
        })
        .filter(|i| *i < options.len())
        .collect()
}

// ---------------------------------------------------------------- diagrams

/// A box of a `Diagram`.
#[derive(Clone, PartialEq, Debug)]
pub struct BoxInfo {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub tone: String,
}

/// An arrow of a `Diagram`, between two of its boxes by index.
#[derive(Clone, PartialEq, Debug)]
pub struct Arrow {
    pub from: usize,
    pub to: usize,
    pub label: Option<String>,
    pub dashed: bool,
}

/// The index of the box an edge names: by its id, or else by its label; a name no box has
/// gets a box of its own, since an arrow to nothing helps no one.
fn find(boxes: &mut Vec<BoxInfo>, name: &str) -> usize {
    let name = name.trim();
    let same = |a: &str| a.eq_ignore_ascii_case(name);
    if let Some(i) = boxes.iter().position(|b| b.id == name) {
        return i;
    }
    if let Some(i) = boxes.iter().position(|b| same(&b.id) || same(&b.label)) {
        return i;
    }
    boxes.push(BoxInfo {
        id: name.to_string(),
        label: name.to_string(),
        detail: None,
        tone: "neutral".into(),
    });
    boxes.len() - 1
}

/// A `Diagram`'s boxes and the arrows between them.
pub fn diagram(node: &Node) -> (Vec<BoxInfo>, Vec<Arrow>) {
    let mut boxes: Vec<BoxInfo> = nodes(node.arg("nodes"), "DiagramNode")
        .iter()
        .map(|b| BoxInfo {
            id: b.str("id"),
            label: b.opt("label").unwrap_or_else(|| b.str("id")),
            detail: b.opt("detail"),
            tone: b.opt("tone").unwrap_or_else(|| "neutral".into()),
        })
        .collect();
    let arrows = nodes(node.arg("edges"), "DiagramEdge")
        .iter()
        .filter(|e| !e.str("from").trim().is_empty() && !e.str("to").trim().is_empty())
        .map(|e| Arrow {
            from: find(&mut boxes, &e.str("from")),
            to: find(&mut boxes, &e.str("to")),
            label: e.opt("label"),
            dashed: e.str("style") == "dashed",
        })
        .collect();
    (boxes, arrows)
}

/// The index of the actor a message names; one that isn't listed joins the others.
fn actor(actors: &mut Vec<String>, name: &str) -> usize {
    let name = name.trim();
    match actors.iter().position(|a| a.eq_ignore_ascii_case(name)) {
        Some(i) => i,
        None => {
            actors.push(name.to_string());
            actors.len() - 1
        }
    }
}

/// A `Sequence`'s actors, and its messages with the actors each goes from and to.
pub fn sequence(node: &Node) -> (Vec<String>, Vec<(usize, usize, Node)>) {
    let mut actors: Vec<String> = node
        .arg("actors")
        .items()
        .iter()
        .map(|a| a.text().trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    let messages = nodes(node.arg("messages"), "Message")
        .into_iter()
        .map(|m| {
            let from = actor(&mut actors, &m.str("from"));
            let to = match m.opt("to") {
                Some(to) => actor(&mut actors, &to),
                None => from,
            };
            (from, to, m)
        })
        .collect();
    (actors, messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(src: &str) -> Node {
        let program = crate::parse(src);
        let state = crate::initial_state(&program);
        crate::Eval::new(&program, &state).root().unwrap()
    }

    #[test]
    fn a_form_sends_its_values_once_they_fit_its_rules() {
        let form = FormInfo::read(&root(
            "root = Form(\"deploy\", Buttons([]), [FormControl(\"Where\", Input(\"env\", \"\", \"text\", {required: true})), FormControl(\"Mail\", Input(\"mail\", \"\", \"email\", {email: true}))])",
        ));
        let mut state = crate::State::new();
        assert!(!form.valid(&state));
        state.insert("env".into(), Value::Str("prod".into()));
        assert!(form.valid(&state));
        state.insert("mail".into(), Value::Str("nope".into()));
        assert!(!form.valid(&state));
        state.insert("mail".into(), Value::Null);
        assert_eq!(
            message("Go", &Value::Null, Some(&form), &state),
            "Go\n\n{\"form\":\"deploy\",\"values\":{\"env\":\"prod\",\"mail\":null}}"
        );
        assert_eq!(message("Go", &Value::Null, None, &state), "Go");
    }

    #[test]
    fn arrows_find_their_boxes_by_id_or_label() {
        let (boxes, arrows) = diagram(&root(
            "root = Diagram([DiagramNode(\"a\", \"Start\")], [DiagramEdge(\"start\", \"b\", \"go\", \"dashed\")])",
        ));
        assert_eq!(boxes.len(), 2);
        assert_eq!((arrows[0].from, arrows[0].to), (0, 1));
        assert!(arrows[0].dashed);
    }

    #[test]
    fn right_options_are_read_however_theyre_given() {
        let options = ["one".to_string(), "two".to_string()];
        let s = |t: &str| Value::Str(t.into());
        assert_eq!(right_options(&Value::Num(1.0), &options), [1]);
        assert_eq!(right_options(&s("B"), &options), [1]);
        assert_eq!(right_options(&s("one"), &options), [0]);
        assert_eq!(right_options(&Value::Num(7.0), &options), [0usize; 0]);
    }
}
