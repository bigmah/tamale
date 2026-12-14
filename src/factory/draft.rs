//! A ticket drafted from a note: the page's form has a box for a sentence or two, and the
//! factory's model fills the fields in from it, for the user to change and save. What's
//! here is what the model is asked and how its answer is read; the run itself is the
//! factory's (`App::draft_ticket`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

/// How long a draft gets. One that reads a repository first takes the longest.
pub const TIMEOUT: Duration = Duration::from_secs(150);

/// The form's fields, as the board's `save` takes them.
const FIELDS: &[&str] = &[
    "title",
    "project",
    "effort",
    "description",
    "acceptance",
    "ship_plan",
];

/// What the board already has, for a draft to choose from rather than invent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    pub projects: Vec<String>,
    pub repos: Vec<String>,
}

/// The repositories a request names: a list, or a line with commas between.
fn repos(request: &Value) -> Vec<String> {
    let clean = |r: &str| Some(r.trim().to_string()).filter(|r| !r.is_empty());
    match request.get("repos") {
        Some(Value::Array(repos)) => repos
            .iter()
            .filter_map(Value::as_str)
            .filter_map(clean)
            .collect(),
        Some(Value::String(repos)) => repos.split([',', '\n']).filter_map(clean).collect(),
        _ => Vec::new(),
    }
}

/// The first repository the form names, if it's a directory on this machine: where the
/// draft may read.
pub fn repository(request: &Value) -> Option<PathBuf> {
    let typed = repos(request).into_iter().next()?;
    let path = match (typed.strip_prefix('~'), std::env::var("HOME")) {
        (Some(rest), Ok(home)) if rest.is_empty() || rest.starts_with('/') => {
            PathBuf::from(format!("{home}{rest}"))
        }
        _ => PathBuf::from(&typed),
    };
    (path.is_absolute() && path.is_dir()).then_some(path)
}

/// What the model is asked: the note, what the form already says, and what the board has.
pub fn prompt(note: &str, form: &Value, known: &Known, repo: Option<&Path>) -> String {
    let mut out = String::from(
        "Write one ticket for a tamale factory's board from the user's note below. A dev (an \
agent) gets the ticket as written and nothing else, and has a worker build it in a git \
worktree, so the ticket has to stand alone. Its fields:\n\
- `title`: the outcome, in a line.\n\
- `project`: the project it belongs to, in a word.\n\
- `repos`: the repositories it touches, as directories (`~/dev/api`). One ticket is one \
reviewable change in one repository.\n\
- `effort`: S, M or L.\n\
- `details`: what to build and why, with the context a dev needs: the files and areas that \
matter, the constraints, what's out of scope. A few short paragraphs or a list, in markdown.\n\
- `acceptance`: what has to be true for it to be done, as a markdown checklist (`- ` lines), \
each a thing that can be checked.\n\
- `ship_plan`: exactly what a go does: where it's merged, whether it's pushed, how it's \
deployed and checked. Only what the note says or the repository makes plain; when neither \
does, leave it empty, and a go merges the work into the repository's branch and stops \
there.\n\n\
Keep to what the note asks for: don't add scope. Where the note leaves something open that a \
dev would have to guess, say so in `details` as an open question rather than deciding it.\n\n",
    );
    match repo {
        Some(repo) => out.push_str(&format!(
            "You are in the ticket's repository, {}. Read what you need to name the files and \
constraints that matter (a handful of files at most: this fills a form the user is waiting \
on). Change nothing.\n\n",
            repo.display()
        )),
        None => out.push_str(
            "No repository of this machine's is named, so write from the note alone: don't go \
looking through files.\n\n",
        ),
    }
    if !known.projects.is_empty() {
        out.push_str(&format!(
            "Projects on the board so far: {}. Use one of them if it fits.\n",
            known.projects.join(", ")
        ));
    }
    if !known.repos.is_empty() {
        out.push_str(&format!(
            "Repositories on the board so far: {}. Name one only if the note is about it.\n",
            known.repos.join(", ")
        ));
    }
    let mut written = serde_json::Map::new();
    for key in FIELDS {
        if let Some(value) = form.get(*key).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            // The form's own name for the ticket's text is `description`.
            let key = if *key == "description" {
                "details"
            } else {
                key
            };
            written.insert(key.to_string(), json!(value.trim()));
        }
    }
    let named = repos(form);
    if !named.is_empty() {
        written.insert("repos".into(), json!(named));
    }
    if !written.is_empty() {
        out.push_str(&format!(
            "\nThe form already has these. Keep what the user wrote unless the note says to \
change it, and build on it:\n{}\n",
            Value::Object(written)
        ));
    }
    out.push_str(&format!(
        "\nReply with one JSON object and nothing else (no prose, no code fence), with the \
keys title, project, repos (an array), effort, details, acceptance and ship_plan.\n\n\
<note>\n{}\n</note>",
        note.trim()
    ));
    out
}

/// The model's reply as the form's fields: `title`, `project`, `repos`, `effort`,
/// `description`, `acceptance`, `ship_plan`.
pub fn parse(reply: &str) -> Result<Value, String> {
    let unreadable =
        || "The draft didn't come back as a ticket. Try again, or write it here.".to_string();
    // Whatever is around it (a fence, a line of prose), the object is the answer.
    let (start, end) = reply
        .find('{')
        .zip(reply.rfind('}'))
        .filter(|(start, end)| start < end)
        .ok_or_else(unreadable)?;
    let object: Value = serde_json::from_str(&reply[start..=end]).map_err(|_| unreadable())?;
    let text = |key: &str| match object.get(key) {
        Some(Value::String(text)) => text.trim().to_string(),
        // A checklist given as a list.
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|item| format!("- {}", item.trim().trim_start_matches("- ")))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let title = text("title");
    if title.is_empty() {
        return Err(unreadable());
    }
    let effort = text("effort").to_uppercase();
    let details = match text("details") {
        details if details.is_empty() => text("description"),
        details => details,
    };
    Ok(json!({
        "title": title,
        "project": text("project"),
        "repos": repos(&object),
        "effort": if matches!(effort.as_str(), "S" | "M" | "L") { effort } else { String::new() },
        "description": details,
        "acceptance": text("acceptance"),
        "ship_plan": text("ship_plan"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_is_asked_with_the_note_what_the_form_has_and_what_the_board_has() {
        let known = Known {
            projects: vec!["api".into(), "web".into()],
            repos: vec!["~/dev/api".into()],
        };
        let form = json!({
            "blurb": "ignored here",
            "title": " ",
            "project": "api",
            "repos": "~/dev/api, ~/dev/web",
            "description": "Clients hammer /search.",
        });
        let asked = prompt(" rate limit search ", &form, &known, None);
        assert!(
            asked.ends_with("<note>\nrate limit search\n</note>"),
            "{asked}"
        );
        assert!(asked.contains("Projects on the board so far: api, web."));
        assert!(asked.contains("Repositories on the board so far: ~/dev/api."));
        // What's written stays, under the names the model answers with; what's empty isn't
        // mentioned.
        assert!(
            asked.contains(r#""details":"Clients hammer /search.""#),
            "{asked}"
        );
        assert!(
            asked.contains(r#""repos":["~/dev/api","~/dev/web"]"#),
            "{asked}"
        );
        assert!(!asked.contains(r#""title""#), "{asked}");
        assert!(asked.contains("write from the note alone"));
        // With a repository to read, it's told where it is and to change nothing.
        let here = prompt(
            "x",
            &json!({}),
            &Known::default(),
            Some(Path::new("/repo/api")),
        );
        assert!(here.contains("/repo/api") && here.contains("Change nothing"));
        assert!(!here.contains("The form already has") && !here.contains("on the board so far"));
    }

    #[test]
    fn a_reply_is_read_as_the_forms_fields_whatever_is_around_it() {
        let reply = "Here it is:\n```json\n{\"title\": \" Rate limits on search \", \
            \"project\": \"api\", \"repos\": [\"~/dev/api\", \" \"], \"effort\": \"m\", \
            \"details\": \"Limit each client.\", \
            \"acceptance\": [\"A 429 past 10 a second\", \"- Tests pass\"], \
            \"ship_plan\": \"\", \"extra\": 1}\n```";
        assert_eq!(
            parse(reply).unwrap(),
            json!({
                "title": "Rate limits on search",
                "project": "api",
                "repos": ["~/dev/api"],
                "effort": "M",
                "description": "Limit each client.",
                "acceptance": "- A 429 past 10 a second\n- Tests pass",
                "ship_plan": "",
            })
        );
        // The form's own name for the text works too, and an effort that isn't one is left out.
        let other =
            parse(r#"{"title": "x", "description": "d", "effort": "huge", "repos": "a, b"}"#);
        let other = other.unwrap();
        assert_eq!(other["description"], "d");
        assert_eq!(other["effort"], "");
        assert_eq!(other["repos"], json!(["a", "b"]));
        // Whether a ticket ships without review is the user's to say, in the form: a draft
        // that says so isn't heard.
        let keen = parse(r#"{"title": "x", "skip_review": true}"#).unwrap();
        assert!(keen.get("skip_review").is_none(), "{keen}");
        for unreadable in ["", "I can't.", "{not json}", r#"{"title": " "}"#, "} {"] {
            assert!(parse(unreadable).is_err(), "{unreadable}");
        }
    }

    #[test]
    fn a_draft_reads_only_a_repository_that_is_a_directory_here() {
        let dir = std::env::temp_dir().join(format!("tamale-draft-{}", crate::session::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let named = |repos: Value| repository(&json!({ "repos": repos }));
        assert_eq!(
            named(json!([dir.display().to_string(), "/nowhere"])),
            Some(dir.clone())
        );
        assert_eq!(
            named(json!(format!("{}, /nowhere", dir.display()))),
            Some(dir.clone())
        );
        // Not one that's missing, relative, or not given.
        assert_eq!(named(json!(["/nowhere/at/all"])), None);
        assert_eq!(named(json!(["api"])), None);
        assert_eq!(named(json!([])), None);
        assert_eq!(repository(&json!({})), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
