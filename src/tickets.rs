//! Writing tickets onto this machine's factory board from anywhere else: any session's
//! `create_tickets` tool, and `tamale tickets add` for a script.
//!
//! A machine has one factory, which is the only writer of its board (see
//! [`crate::factory`]). When it's running, the tickets are asked of it as its page asks for
//! one (`{"t":"factory_op","op":"save"}`), over the socket its page uses, so the board on
//! screen shows them at once. When it isn't, nothing else writes the board either: its lock
//! is taken for the moment it takes to add them, and the factory finds them when it starts.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

use rig_core::completion::ToolDefinition;
use serde_json::{Value, json};

pub const TOOL: &str = "create_tickets";

/// How long the factory gets to say it's there, and to answer.
#[cfg(unix)]
const TIMEOUT: Duration = Duration::from_secs(20);
/// The most tickets one call writes.
const MAX_TICKETS: usize = 50;

pub fn definition() -> ToolDefinition {
    ToolDefinition {
        name: TOOL.into(),
        description: "Write tickets onto this machine's tamale factory board, for devs to work \
            later. Use it when the user asks for a ticket or tickets, or to break a larger \
            directive into them. A dev gets a ticket as written and nothing else, so each \
            one stands alone: a title that names the outcome; `details` with the context \
            from this conversation and the code that a dev needs (files, constraints, what's \
            out of scope, what it depends on); acceptance criteria that can each be checked; \
            and a ship plan that says exactly what a go does. One ticket is one reviewable \
            change in one repository: split work that isn't. `repos` defaults to this \
            repository. They go in the backlog unless `status` is ready. Nothing starts: the \
            user starts work from the board. Show the user what you wrote, by id."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "tickets": {
                    "type": "array",
                    "description": "The tickets to write, in the order they should be done",
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string", "description": "The outcome, in a line" },
                            "project": { "type": "string", "description": "The project it belongs to" },
                            "repos": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "The repositories it touches, as directories (~/dev/api); default: this one"
                            },
                            "effort": { "type": "string", "description": "How big it is: S, M or L" },
                            "details": { "type": "string", "description": "What to build and why, with the context a dev needs" },
                            "acceptance": { "type": "string", "description": "What has to be true for it to be done, as a checklist" },
                            "ship_plan": { "type": "string", "description": "Exactly what a go does: where it's merged, whether it's pushed, how it's deployed and checked" }
                        },
                        "required": ["title"]
                    }
                },
                "status": {
                    "type": "string",
                    "enum": ["backlog", "ready"],
                    "description": "Where they go: the backlog (default), or picked up (ready)"
                }
            },
            "required": ["tickets"]
        }),
    }
}

/// A label for a call, when the model gave no description.
pub fn describe(args: &Value) -> String {
    match count(args) {
        1 => "Write a ticket".into(),
        n => format!("Write {n} tickets"),
    }
}

/// The call, condensed: the tickets' titles.
pub fn summarize(args: &Value) -> String {
    let titles: Vec<&str> = list(args)
        .iter()
        .filter_map(|t| t.get("title").and_then(Value::as_str))
        .map(str::trim)
        .collect();
    titles.join(" · ")
}

fn list(args: &Value) -> &[Value] {
    args.get("tickets")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn count(args: &Value) -> usize {
    list(args).len()
}

/// The tickets in `args`, as the factory's board takes them (`Shop::write_ticket`'s
/// request), each with the repository of `cwd` when it names none.
pub fn requests(args: &Value, cwd: &Path) -> Result<Vec<Value>, String> {
    let tickets = list(args);
    if tickets.is_empty() {
        return Err("`tickets` is empty: give at least one, with a title.".into());
    }
    if tickets.len() > MAX_TICKETS {
        return Err(format!(
            "That's {} tickets; write at most {MAX_TICKETS} at a time.",
            tickets.len()
        ));
    }
    let status = match args.get("status").and_then(Value::as_str).map(str::trim) {
        None | Some("") | Some("backlog") => "backlog",
        Some("ready") => "ready",
        Some(other) => {
            return Err(format!(
                "`status` is backlog or ready, not “{other}”: work starts from the board."
            ));
        }
    };
    let here = repository(cwd).map(|root| crate::factory::tilde(&root));
    tickets
        .iter()
        .enumerate()
        .map(|(i, ticket)| {
            let Some(fields) = ticket.as_object() else {
                return Err(format!("Ticket {} isn't an object.", i + 1));
            };
            let title = fields.get("title").and_then(Value::as_str).unwrap_or("");
            if title.trim().is_empty() {
                return Err(format!("Ticket {} has no title.", i + 1));
            }
            let text = |key: &str| fields.get(key).and_then(Value::as_str).unwrap_or("");
            let mut repos: Vec<String> = match fields.get("repos") {
                Some(Value::Array(repos)) => repos
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
                    .collect(),
                // One written as a line, with commas between.
                Some(Value::String(repos)) => repos
                    .split(',')
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
                    .collect(),
                _ => Vec::new(),
            };
            if repos.is_empty()
                && let Some(here) = &here
            {
                repos.push(here.clone());
            }
            // A ticket's text is `details` in the tool, since every tool call's
            // `description` is its step's label; a script's may say `description`.
            let details = match text("details") {
                "" => text("description"),
                details => details,
            };
            Ok(json!({
                "title": title.trim(),
                "project": text("project"),
                "repos": repos,
                "effort": text("effort"),
                "description": details,
                "acceptance": text("acceptance"),
                "ship_plan": text("ship_plan"),
                "status": status,
            }))
        })
        .collect()
}

/// The repository `dir` is in: the nearest directory up from it with a `.git`.
fn repository(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Writes the tickets in `args` onto this machine's board. What was written, or why
/// nothing could be.
pub async fn create(args: &Value, cwd: &Path) -> Result<String, String> {
    let requests = requests(args, cwd)?;
    let written = deliver(&requests).await?;
    Ok(written)
}

#[cfg(unix)]
async fn deliver(requests: &[Value]) -> Result<String, String> {
    match crate::background::hold_factory_lock() {
        // No factory: nothing else writes the board while this has the lock.
        Ok(lock) => {
            let path = crate::factory::board_path()?;
            let written = write_board(path, requests);
            drop(lock);
            let written = written?;
            Ok(format!(
                "{written}\nThis machine's factory isn't running, so they wait on its board: \
                 `tamale factory` (or /factory) opens it."
            ))
        }
        Err(_) => match crate::background::running_factory() {
            Some(id) => ask_factory(id, requests).await,
            None => Err("This machine's factory runs in a terminal of its own \
                 (--foreground), which can't be reached from here. Ask it there for the \
                 tickets, or start it in the background."
                .into()),
        },
    }
}

#[cfg(not(unix))]
async fn deliver(requests: &[Value]) -> Result<String, String> {
    write_board(crate::factory::board_path()?, requests)
}

/// Writes the tickets onto the board at `path` directly: only when its factory isn't
/// running.
fn write_board(path: PathBuf, requests: &[Value]) -> Result<String, String> {
    let shop = crate::factory::Shop::at(path, crate::config::HubSettings::default(), |_| {})?;
    let mut lines = Vec::new();
    for request in requests {
        match shop.write_ticket(request) {
            Ok(line) => lines.push(line),
            Err(e) => {
                let title = request["title"].as_str().unwrap_or("");
                return Err(written_then(&lines, &format!("“{title}”: {e}")));
            }
        }
    }
    Ok(lines.join("\n"))
}

/// What was written before something went wrong, and what did.
fn written_then(lines: &[String], problem: &str) -> String {
    if lines.is_empty() {
        problem.to_string()
    } else {
        format!("Wrote {}, then: {problem}", lines.join(" "))
    }
}

/// Asks the factory running here (server `id`) to write the tickets, as its page would, and
/// waits for each answer.
#[cfg(unix)]
async fn ask_factory(id: u32, requests: &[Value]) -> Result<String, String> {
    use crate::remote::{Connection, Event, Incoming};
    let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    let connection = Connection::local(id, move |event| {
        let _ = tx.send(event);
    });
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        match next(&mut events, deadline).await? {
            Event::Live => break,
            Event::Stopped(why) => return Err(format!("Couldn't reach the factory: {why}")),
            Event::Connecting(_) | Event::Message(_) => {}
        }
    }
    // One at a time, so they're numbered in the order given.
    let mut lines = Vec::new();
    for (seq, request) in (1u64..).zip(requests) {
        let mut message = request.clone();
        message["t"] = json!("factory_op");
        message["op"] = json!("save");
        message["seq"] = json!(seq);
        connection.send(message);
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let result = loop {
            match next(&mut events, deadline).await? {
                Event::Message(Incoming::Reply { seq: got, result }) if got == seq => break result,
                Event::Stopped(why) => {
                    return Err(written_then(&lines, &format!("the factory went: {why}")));
                }
                _ => {}
            }
        };
        match result {
            Ok(line) => lines.push(line),
            Err(e) => {
                let title = request["title"].as_str().unwrap_or("");
                return Err(written_then(&lines, &format!("“{title}”: {e}")));
            }
        }
    }
    Ok(format!(
        "{}\nThey're on the factory's board.",
        lines.join("\n")
    ))
}

/// The connection's next event, by `deadline`.
#[cfg(unix)]
async fn next(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<crate::remote::Event>,
    deadline: tokio::time::Instant,
) -> Result<crate::remote::Event, String> {
    match tokio::time::timeout_at(deadline, events.recv()).await {
        Ok(Some(event)) => Ok(event),
        Ok(None) => Err("The connection to the factory ended.".to_string()),
        Err(_) => Err("The factory didn't answer in time.".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_reads_as_the_boards_requests_with_this_repository_by_default() {
        let dir = std::env::temp_dir().join(format!("tamale-tickets-{}", crate::session::new_id()));
        let inner = dir.join("src");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let args = json!({
            "tickets": [
                { "title": " Rate limits ", "details": "Limit /search.", "effort": "M" },
                { "title": "Dark mode", "repos": ["~/dev/web"], "description": "From a script." },
                { "title": "Both", "repos": "~/dev/a, ~/dev/b" },
            ],
            "status": "ready",
        });
        let requests = requests(&args, &inner).unwrap();
        let here = crate::factory::tilde(&dir);
        assert_eq!(requests[0]["title"], "Rate limits");
        assert_eq!(requests[0]["description"], "Limit /search.");
        assert_eq!(requests[0]["repos"], json!([here]));
        assert_eq!(requests[0]["status"], "ready");
        assert_eq!(requests[1]["repos"], json!(["~/dev/web"]));
        assert_eq!(requests[1]["description"], "From a script.");
        assert_eq!(requests[2]["repos"], json!(["~/dev/a", "~/dev/b"]));
        // What can't be written says why, and nothing is.
        for (args, why) in [
            (json!({ "tickets": [] }), "empty"),
            (
                json!({ "tickets": [{ "title": "a" }, { "details": "x" }] }),
                "Ticket 2 has no title",
            ),
            (
                json!({ "tickets": [{ "title": "a" }], "status": "working" }),
                "backlog or ready",
            ),
        ] {
            let refused = super::requests(&args, &inner).unwrap_err();
            assert!(refused.contains(why), "{refused}");
        }
        assert_eq!(describe(&args), "Write 3 tickets");
        assert_eq!(summarize(&args), "Rate limits · Dark mode · Both");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_factory_running_the_tickets_go_straight_onto_its_board() {
        let dir = std::env::temp_dir().join(format!("tamale-tickets-{}", crate::session::new_id()));
        let path = dir.join("board.json");
        let args = json!({ "tickets": [{ "title": "Rate limits" }, { "title": "Dark mode" }] });
        let requests = requests(&args, &dir).unwrap();
        let said = write_board(path.clone(), &requests).unwrap();
        assert_eq!(
            said,
            "T-1 “Rate limits” is in backlog.\nT-2 “Dark mode” is in backlog."
        );
        let board = crate::factory::Board::load(&path).unwrap();
        assert_eq!(board.tickets.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
