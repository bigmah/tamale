//! This machine's factory board from anywhere else: any session's `create_tickets`,
//! `read_tickets` and `edit_ticket` tools, and `tamale tickets add|list|show|edit|rm` for a
//! script.
//!
//! A machine has one factory, which is the only writer of its board (see
//! [`crate::factory`]). When it's running, each thing is asked of it as its page asks
//! (`{"t":"factory_op","op":"save"}`, and `list`, `read`, `delete`), over the socket its
//! page uses, so the board on screen shows a change at once. When it isn't, nothing else
//! writes the board either: its lock is taken for the moment it takes, and the factory
//! finds what was written when it starts.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

use rig_core::completion::ToolDefinition;
use serde_json::{Value, json};

pub const TOOL: &str = "create_tickets";
/// The board, or one ticket in full: it changes nothing.
pub const READ: &str = "read_tickets";
/// Changes a ticket that's on the board.
pub const EDIT: &str = "edit_ticket";

/// Whether `name` is one of a session's tools for this machine's board.
pub fn is_tool(name: &str) -> bool {
    matches!(name, TOOL | READ | EDIT)
}

/// The fields of a ticket a call may write.
const FIELDS: &[&str] = &["title", "project", "effort", "acceptance", "ship_plan"];

/// How long the factory gets to say it's there, and to answer.
#[cfg(unix)]
const TIMEOUT: Duration = Duration::from_secs(20);
/// The most tickets one call writes.
const MAX_TICKETS: usize = 50;

/// A session's tools for this machine's board.
pub fn definitions() -> Vec<ToolDefinition> {
    vec![
        definition(),
        ToolDefinition {
            name: READ.into(),
            description: "Read this machine's tamale factory board. Without `ticket`: the \
                tickets on it, each one's id, where it is (backlog, ready, working, review, \
                shipping, done, failed), its title, the dev it's assigned to and the latest \
                word on it; `status` keeps to one of those, and `trash` lists the trash. \
                With `ticket`: that one in full, with its description, acceptance criteria \
                and ship plan, and the dev's review once it's up. Use it before editing a \
                ticket, to see what's already written, and when the user asks where work \
                stands."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "ticket": { "type": "string", "description": "A ticket's id, like T-3, to read it in full" },
                    "status": { "type": "string", "description": "Only tickets in this status; `trash` lists the ones in the trash" }
                }
            }),
        },
        ToolDefinition {
            name: EDIT.into(),
            description: "Change a ticket on this machine's tamale factory board: only the \
                fields given, each replacing what's there, so read the ticket first \
                (read_tickets) and give a field whole. Use it when the user asks to change, \
                tighten or add to a ticket, or when what you've learned here makes one \
                wrong. `status` moves it between backlog, ready and done by hand. Nothing \
                starts and no dev is told: a dev that already has the ticket was given it as \
                it was. `skip_review` is the user's choice alone: give it only when they \
                asked, of this ticket, that it ship without their review (or get it back). \
                Say what you changed, by id."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "ticket": { "type": "string", "description": "The id of the ticket to change, like T-3" },
                    "title": { "type": "string", "description": "The outcome, in a line" },
                    "project": { "type": "string", "description": "The project it belongs to" },
                    "repos": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "The repositories it touches, as directories (~/dev/api)"
                    },
                    "effort": { "type": "string", "description": "How big it is: S, M or L" },
                    "details": { "type": "string", "description": "What to build and why, with the context a dev needs" },
                    "acceptance": { "type": "string", "description": "What has to be true for it to be done, as a checklist" },
                    "ship_plan": { "type": "string", "description": "Exactly what a go does: where it's merged, whether it's pushed, how it's deployed and checked" },
                    "skip_review": { "type": "boolean", "description": "true: the ticket ships as soon as its dev is done, without the user's go. Only when the user asked for that for this ticket, never on your own judgement; false puts the review back. Not while a dev has the ticket" },
                    "status": { "type": "string", "enum": ["backlog", "ready", "done"] }
                },
                "required": ["ticket"]
            }),
        },
    ]
}

fn definition() -> ToolDefinition {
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
            user starts work from the board. Every ticket is reviewed by the user before it \
            ships; `skip_review` is only for one the user said ships without their review. Show the user what you wrote, by id. \
            edit_ticket changes one that's already there."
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
                            "ship_plan": { "type": "string", "description": "Exactly what a go does: where it's merged, whether it's pushed, how it's deployed and checked" },
                            "skip_review": { "type": "boolean", "description": "true: the ticket ships as soon as its dev is done, without the user's go. Only when the user asked for that for this ticket, never on your own judgement: left out, the user reviews it before it ships" }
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
pub fn describe(name: &str, args: &Value) -> String {
    let ticket = text(args, "ticket");
    match name {
        READ if ticket.is_empty() => "Read the factory's board".into(),
        READ => format!("Read {ticket}"),
        EDIT => format!("Edit {ticket}"),
        _ => match count(args) {
            1 => "Write a ticket".into(),
            n => format!("Write {n} tickets"),
        },
    }
}

/// The call, condensed: the tickets' titles, or the ticket and what of it.
pub fn summarize(name: &str, args: &Value) -> String {
    let ticket = text(args, "ticket");
    match name {
        READ => match (ticket, text(args, "status")) {
            ("", "") => "the board".into(),
            ("", status) => status.to_string(),
            (ticket, _) => ticket.to_string(),
        },
        EDIT => {
            let changed: Vec<&str> = FIELDS
                .iter()
                .chain(&["repos", "details", "status", "skip_review"])
                .copied()
                .filter(|key| args.get(key).is_some_and(|v| !v.is_null()))
                .collect();
            format!("{ticket}: {}", changed.join(", "))
        }
        _ => {
            let titles: Vec<&str> = list(args)
                .iter()
                .filter_map(|t| t.get("title").and_then(Value::as_str))
                .map(str::trim)
                .collect();
            titles.join(" · ")
        }
    }
}

fn text<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// A ticket's repositories as a call gives them: a list, or a line with commas between.
fn repos(value: Option<&Value>) -> Option<Vec<String>> {
    let clean = |r: &str| Some(r.trim().to_string()).filter(|r| !r.is_empty());
    match value? {
        Value::Array(repos) => Some(
            repos
                .iter()
                .filter_map(Value::as_str)
                .filter_map(clean)
                .collect(),
        ),
        Value::String(repos) => Some(repos.split(',').filter_map(clean).collect()),
        _ => None,
    }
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
            let mut repos = repos(fields.get("repos")).unwrap_or_default();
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
            let mut request = json!({
                "op": "save",
                "title": title.trim(),
                "project": text("project"),
                "repos": repos,
                "effort": text("effort"),
                "description": details,
                "acceptance": text("acceptance"),
                "ship_plan": text("ship_plan"),
                "status": status,
            });
            // Only a ticket that says so in as many words: anything else is reviewed.
            if fields.get("skip_review").and_then(Value::as_bool) == Some(true) {
                request["skip_review"] = json!(true);
            }
            Ok(request)
        })
        .collect()
}

/// What `read_tickets` asks of the board: the list, or one ticket.
pub fn read_request(args: &Value) -> Value {
    match text(args, "ticket") {
        "" => json!({ "op": "list", "status": text(args, "status") }),
        ticket => json!({ "op": "read", "ticket": ticket }),
    }
}

/// What `edit_ticket` asks of the board: the ticket, and only the fields the call gives
/// (`Shop::write_ticket`'s request for one that's there).
pub fn edit_request(args: &Value) -> Result<Value, String> {
    let ticket = text(args, "ticket");
    if ticket.is_empty() {
        return Err(
            "`ticket` says which to change: its id, like T-3 (read_tickets lists \
             them). create_tickets writes a new one."
                .into(),
        );
    }
    let mut request = json!({ "op": "save", "ticket": ticket });
    let given = |key: &str| args.get(key).and_then(Value::as_str);
    for key in FIELDS {
        if let Some(value) = given(key) {
            request[*key] = json!(value);
        }
    }
    if given("title").is_some_and(|title| title.trim().is_empty()) {
        return Err("A ticket keeps a title: give the new one, or leave `title` out.".into());
    }
    // As in `create_tickets`: `details` in the tool, `description` from a script.
    if let Some(details) = given("details").or_else(|| given("description")) {
        request["description"] = json!(details);
    }
    if let Some(repos) = repos(args.get("repos")) {
        request["repos"] = json!(repos);
    }
    match args.get("skip_review") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(skip)) => request["skip_review"] = json!(skip),
        Some(_) => return Err("`skip_review` is true or false.".into()),
    }
    match text(args, "status") {
        "" => {}
        status @ ("backlog" | "ready" | "done") => request["status"] = json!(status),
        other => {
            return Err(format!(
                "`status` is backlog, ready or done, not “{other}”: a ticket gets anywhere \
                 else through a dev, from the board."
            ));
        }
    }
    if request.as_object().is_some_and(|fields| fields.len() == 2) {
        return Err(format!(
            "Nothing to change in {ticket}: give the fields to replace."
        ));
    }
    Ok(request)
}

/// The repository `dir` is in: the nearest directory up from it with a `.git`.
fn repository(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Runs one of a session's tools for this machine's board (see [`is_tool`]). What it
/// found or did, or why it couldn't.
pub async fn call(name: &str, args: &Value, cwd: &Path) -> Result<String, String> {
    match name {
        READ => read(args).await,
        EDIT => edit(args).await,
        _ => create(args, cwd).await,
    }
}

/// Writes the tickets in `args` onto this machine's board. What was written, or why
/// nothing could be.
pub async fn create(args: &Value, cwd: &Path) -> Result<String, String> {
    let requests = requests(args, cwd)?;
    let (written, running) = deliver(&requests).await?;
    Ok(format!(
        "{written}\n{}",
        if running {
            "They're on the factory's board."
        } else {
            "This machine's factory isn't running, so they wait on its board: `tamale \
             factory` (or /factory) opens it."
        }
    ))
}

/// The board's tickets, or one in full (`read_tickets`).
pub async fn read(args: &Value) -> Result<String, String> {
    let (read, _) = deliver(&[read_request(args)]).await?;
    // The board's own words name the factory's tools; these are a session's.
    Ok(read
        .replace("list_tickets", READ)
        .replace("write_ticket adds a ticket", "create_tickets adds a ticket")
        .replace(
            "restore_ticket puts it back",
            "the factory's board puts it back",
        )
        .replace(
            "restore_ticket puts one back",
            "the factory's board puts one back",
        ))
}

/// Changes one ticket on the board (`edit_ticket`).
pub async fn edit(args: &Value) -> Result<String, String> {
    let (changed, _) = deliver(&[edit_request(args)?]).await?;
    Ok(changed)
}

/// Moves a ticket into the board's trash (`tamale tickets rm`), where it stays 30 days.
pub async fn trash(ticket: &str) -> Result<String, String> {
    let (said, _) = deliver(&[json!({ "op": "delete", "ticket": ticket })]).await?;
    Ok(said.replace(
        "restore_ticket puts it back",
        "the factory's board puts it back",
    ))
}

/// Asks the board for each of `requests`, in order: what it answered, and whether the
/// factory is running.
#[cfg(unix)]
async fn deliver(requests: &[Value]) -> Result<(String, bool), String> {
    match crate::background::hold_factory_lock() {
        // No factory: nothing else writes the board while this has the lock.
        Ok(lock) => {
            let path = crate::factory::board_path()?;
            let answered = on_board(path, requests);
            drop(lock);
            Ok((answered?, false))
        }
        Err(_) => match crate::background::running_factory() {
            Some(id) => Ok((ask_factory(id, requests).await?, true)),
            None => Err("This machine's factory runs in a terminal of its own \
                 (--foreground), which can't be reached from here. Ask it there, or start \
                 it in the background."
                .into()),
        },
    }
}

#[cfg(not(unix))]
async fn deliver(requests: &[Value]) -> Result<(String, bool), String> {
    Ok((on_board(crate::factory::board_path()?, requests)?, false))
}

/// Does each of `requests` on the board at `path` directly: only when its factory isn't
/// running.
fn on_board(path: PathBuf, requests: &[Value]) -> Result<String, String> {
    let shop = crate::factory::Shop::at(path, crate::config::HubSettings::default(), |_| {})?;
    let mut lines = Vec::new();
    for request in requests {
        match shop.ticket_op(request) {
            Ok(line) => lines.push(line),
            Err(e) => return Err(done_then(&lines, &named(request, &e))),
        }
    }
    Ok(lines.join("\n"))
}

/// Why a request was refused, with the title of the ticket it would have written.
fn named(request: &Value, why: &str) -> String {
    match request["title"].as_str() {
        Some(title) if request.get("ticket").is_none() => format!("“{title}”: {why}"),
        _ => why.to_string(),
    }
}

/// What was done before something went wrong, and what did.
fn done_then(lines: &[String], problem: &str) -> String {
    if lines.is_empty() {
        problem.to_string()
    } else {
        format!("Wrote {}, then: {problem}", lines.join(" "))
    }
}

/// Asks the factory running here (server `id`) for each of `requests`, as its page would,
/// and waits for each answer.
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
    // One at a time, so new tickets are numbered in the order given.
    let mut lines = Vec::new();
    for (seq, request) in (1u64..).zip(requests) {
        let mut message = request.clone();
        message["t"] = json!("factory_op");
        message["seq"] = json!(seq);
        connection.send(message);
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let result = loop {
            match next(&mut events, deadline).await? {
                Event::Message(Incoming::Reply { seq: got, result }) if got == seq => break result,
                Event::Stopped(why) => {
                    return Err(done_then(&lines, &format!("the factory went: {why}")));
                }
                _ => {}
            }
        };
        match result {
            Ok(line) => lines.push(line),
            Err(e) => return Err(done_then(&lines, &named(request, &e))),
        }
    }
    Ok(lines.join("\n"))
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
        assert_eq!(requests[0]["op"], "save");
        // A ticket is reviewed unless it says, as a boolean, that it isn't.
        assert!(requests.iter().all(|r| r.get("skip_review").is_none()));
        let skips = json!({ "tickets": [
            { "title": "a", "skip_review": true },
            { "title": "b", "skip_review": false },
            { "title": "c", "skip_review": "yes" },
        ] });
        let skips = super::requests(&skips, &inner).unwrap();
        assert_eq!(skips[0]["skip_review"], true);
        assert!(skips[1].get("skip_review").is_none() && skips[2].get("skip_review").is_none());
        assert_eq!(describe(TOOL, &args), "Write 3 tickets");
        assert_eq!(summarize(TOOL, &args), "Rate limits · Dark mode · Both");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edit_asks_for_only_the_fields_given_and_a_read_for_the_list_or_one() {
        let args = json!({
            "ticket": " t3 ",
            "details": "Limit /search to 10 a second.",
            "repos": "~/dev/api, ~/dev/web",
            "status": "ready",
            "description": "Tighten T-3",
        });
        // The tool's own `description` is its step's label: `details` is the ticket's.
        assert_eq!(
            edit_request(&args).unwrap(),
            json!({
                "op": "save",
                "ticket": "t3",
                "description": "Limit /search to 10 a second.",
                "repos": ["~/dev/api", "~/dev/web"],
                "status": "ready",
            })
        );
        assert_eq!(describe(EDIT, &args), "Edit t3");
        assert_eq!(summarize(EDIT, &args), "t3: repos, details, status");
        // A field given empty clears it; one left out stays.
        let cleared = edit_request(&json!({ "ticket": "T-3", "acceptance": "" })).unwrap();
        assert_eq!(
            cleared,
            json!({ "op": "save", "ticket": "T-3", "acceptance": "" })
        );
        // Whether it ships without review is changed either way, and only by a boolean.
        assert_eq!(
            edit_request(&json!({ "ticket": "T-3", "skip_review": false })).unwrap(),
            json!({ "op": "save", "ticket": "T-3", "skip_review": false })
        );
        assert_eq!(
            edit_request(&json!({ "ticket": "T-3", "skip_review": true })).unwrap()["skip_review"],
            true
        );
        for (args, why) in [
            (
                json!({ "ticket": "T-3", "skip_review": "yes" }),
                "true or false",
            ),
            (json!({ "title": "No id" }), "which to change"),
            (json!({ "ticket": "T-3" }), "Nothing to change"),
            (json!({ "ticket": "T-3", "title": " " }), "keeps a title"),
            (
                json!({ "ticket": "T-3", "status": "working" }),
                "backlog, ready or done",
            ),
        ] {
            let refused = edit_request(&args).unwrap_err();
            assert!(refused.contains(why), "{refused}");
        }

        assert_eq!(
            read_request(&json!({ "status": "review" })),
            json!({ "op": "list", "status": "review" })
        );
        assert_eq!(
            read_request(&json!({ "ticket": "T-3", "status": "review" })),
            json!({ "op": "read", "ticket": "T-3" })
        );
        assert_eq!(describe(READ, &json!({})), "Read the factory's board");
        assert_eq!(summarize(READ, &json!({ "ticket": "T-3" })), "T-3");
        assert!(is_tool(TOOL) && is_tool(READ) && is_tool(EDIT) && !is_tool("write_ticket"));
        for def in definitions() {
            assert!(is_tool(&def.name), "{}", def.name);
        }
    }

    #[test]
    fn with_no_factory_running_the_tickets_go_straight_onto_its_board() {
        let dir = std::env::temp_dir().join(format!("tamale-tickets-{}", crate::session::new_id()));
        let path = dir.join("board.json");
        let args = json!({ "tickets": [{ "title": "Rate limits" }, { "title": "Dark mode" }] });
        let requests = requests(&args, &dir).unwrap();
        let said = on_board(path.clone(), &requests).unwrap();
        assert_eq!(
            said,
            "T-1 “Rate limits” is in backlog.\nT-2 “Dark mode” is in backlog."
        );
        let board = crate::factory::Board::load(&path).unwrap();
        assert_eq!(board.tickets.len(), 2);

        // They're read back, changed and put in the trash the same way.
        let ask = |request: Value| on_board(path.clone(), &[request]);
        let listed = ask(read_request(&json!({}))).unwrap();
        assert!(
            listed.contains("[T-1] backlog · “Rate limits”") && listed.contains("[T-2]"),
            "{listed}"
        );
        let edit = json!({ "ticket": "T-2", "details": "Follow the system.", "status": "ready" });
        assert_eq!(
            ask(edit_request(&edit).unwrap()).unwrap(),
            "T-2 “Dark mode” is in ready."
        );
        let read = ask(read_request(&json!({ "ticket": "t2" }))).unwrap();
        assert!(
            read.contains("Status: ready") && read.contains("Follow the system."),
            "{read}"
        );
        let board = crate::factory::Board::load(&path).unwrap();
        assert_eq!(board.tickets[1].title, "Dark mode");
        assert_eq!(board.tickets[1].description, "Follow the system.");
        assert_eq!(board.tickets[0].description, "");

        let gone = ask(json!({ "op": "delete", "ticket": "T-1" })).unwrap();
        assert!(gone.contains("T-1") && gone.contains("trash"), "{gone}");
        let board = crate::factory::Board::load(&path).unwrap();
        assert_eq!((board.tickets.len(), board.trash.len()), (1, 1));
        // One that isn't there says so, and nothing but a ticket's own is done from here.
        let missing = ask(edit_request(&json!({ "ticket": "T-9", "title": "x" })).unwrap());
        assert!(missing.unwrap_err().contains("T-9"));
        let refused = ask(json!({ "op": "start", "ticket": "T-2" })).unwrap_err();
        assert!(refused.contains("start"), "{refused}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
