//! Devs: sessions that take a ticket and see it through to shipped, with the user deciding
//! one thing along the way.
//!
//! A dev doesn't write the change. It turns the ticket into a spec for a worker (see
//! [`crate::worker`]), reads what the worker did, and puts that up for review: a **go**
//! ships it, by the ticket's ship plan; a **no go** comes with feedback, and a fresh worker
//! takes it on. So a dev is the gatekeeper between the work and the user, and its own
//! conversation stays small however large the change.
//!
//! Where a dev is with its ticket is a [`Phase`], which its own tool calls move:
//!
//! - the `worker` tool starting puts it in `working` (and counts a round);
//! - [`SUBMIT`] puts it in `review`, and the reply that ends that turn is the review;
//! - a verdict (the page's buttons, `/go` and `/nogo`, or a factory's) puts it in
//!   `shipping`, or back in `working`;
//! - a ticket its factory handed over as shipping without review is never in `review`: it
//!   stays in `working` while the review is written, and the end of that turn puts it in
//!   `shipping` with [`SHIP_UNREVIEWED_PROMPT`] for a go;
//! - [`FINISH`] ends it, `shipped` or `failed`.
//!
//! A dev works for whoever types into it, or for a factory (see [`crate::factory`]), which
//! sends it tickets from its board and reads the phase back to move their cards.

use rig_core::completion::ToolDefinition;
use serde_json::{Value, json};

use crate::workspace::Workspace;

pub const SUBMIT: &str = "submit_review";
pub const FINISH: &str = "finish_ticket";

pub fn is_tool(name: &str) -> bool {
    matches!(name, SUBMIT | FINISH)
}

/// Where a dev is with its ticket.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// No ticket, or none started on.
    #[default]
    Idle,
    /// On it: writing the spec, waiting for a worker, or reading what it did.
    Working,
    /// Up for the user's go or no go.
    Review,
    /// It was a go.
    Shipping,
    Shipped,
    Failed,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Review => "review",
            Self::Shipping => "shipping",
            Self::Shipped => "shipped",
            Self::Failed => "failed",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "working" => Self::Working,
            "review" => Self::Review,
            "shipping" => Self::Shipping,
            "shipped" => Self::Shipped,
            "failed" => Self::Failed,
            _ => Self::Idle,
        }
    }

    /// Whether the dev has a ticket it hasn't finished, so can't take another.
    pub fn busy(self) -> bool {
        matches!(self, Self::Working | Self::Review | Self::Shipping)
    }
}

/// What one of a dev's tools tells the app, which keeps the phase.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// [`SUBMIT`]: the work is up for review.
    Review { headline: String },
    /// [`FINISH`]: how the ticket ended.
    Finished { shipped: bool, notes: String },
}

/// A dev's own tools, before `tools::definitions_for` adds them to a coding agent's.
pub fn definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: SUBMIT.into(),
            description: "Put the ticket's work up for the user's go or no go, once a worker \
                has finished it and you've read what it did. Call it right before you write \
                the review: it marks the ticket as waiting for review. Then end your turn \
                with the review itself as your reply. The verdict arrives as the next \
                message; don't ship before it does. A ticket that says it ships without \
                review is put up the same way, and its go follows by itself."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "headline": {
                        "type": "string",
                        "description": "One line on what's ready for review, e.g. \"Rate limits on /api/search, with tests\""
                    }
                },
                "required": ["headline"]
            }),
        },
        ToolDefinition {
            name: FINISH.into(),
            description: "Record how the ticket ended. `shipped`: after a go, once you've \
                carried out the ship plan and checked that it worked. `failed`: shipping \
                didn't work, or the ticket can't be done as written. It closes the ticket, so \
                call it last."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "outcome": { "type": "string", "enum": ["shipped", "failed"] },
                    "notes": {
                        "type": "string",
                        "description": "One or two lines: what went out and where, or what went wrong and how things were left"
                    }
                },
                "required": ["outcome", "notes"]
            }),
        },
    ]
}

/// What a call to one of the dev's tools says, and what it answers. `Err` is the answer to a
/// call that doesn't read.
pub fn note(name: &str, args: &Value) -> Result<(Note, &'static str), String> {
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    match name {
        SUBMIT => {
            let headline = text("headline");
            if headline.is_empty() {
                return Err("Error: `headline` must say what's up for review.".into());
            }
            Ok((
                Note::Review { headline },
                "The ticket is up for review. Now write the review as your reply and end \
                 your turn (where your instructions have the web UI's artifact guide, as an \
                 artifact and nothing else, with any pull request a go opens as a \
                 `PullRequest` in it). The user's verdict arrives as the \
                 next message: a go to ship, or a no go with feedback. (For a ticket that \
                 ships without review, the go follows at once.)",
            ))
        }
        FINISH => {
            let shipped = match text("outcome").as_str() {
                "shipped" => true,
                "failed" => false,
                other => {
                    return Err(format!(
                        "Error: `outcome` is `shipped` or `failed`, not `{other}`."
                    ));
                }
            };
            Ok((
                Note::Finished {
                    shipped,
                    notes: text("notes"),
                },
                if shipped {
                    "Recorded. The ticket is closed; say in a line or two how it ended. This \
                     conversation is cleared after that, so the next ticket starts fresh."
                } else {
                    "Recorded. The ticket is closed; say in a line or two how it ended, and \
                     how things were left."
                },
            ))
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

/// A label for one of the dev's tool calls, when the model gave no description.
pub fn describe(name: &str) -> Option<String> {
    Some(match name {
        SUBMIT => "Put the work up for review".into(),
        FINISH => "Close the ticket".into(),
        _ => return None,
    })
}

/// The raw call, condensed, for the UI.
pub fn summarize(name: &str, args: &Value) -> Option<String> {
    let s = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Some(match name {
        SUBMIT => s("headline"),
        FINISH => match (s("outcome"), s("notes")) {
            (outcome, notes) if notes.is_empty() => outcome,
            (outcome, notes) => format!("{outcome}: {notes}"),
        },
        _ => return None,
    })
}

/// A dev's system prompt: the coding agent's, and how to see a ticket through.
pub fn system_prompt(workspace: &Workspace, web_ui: bool) -> String {
    let mut prompt = crate::agent::system_prompt(workspace, web_ui);
    prompt.push_str(
        "\n# Working as a dev\n\n\
You are a dev: you take a ticket and see it through to shipped. You don't write the change \
yourself. A worker does, in a git worktree of its own, and you are the gatekeeper between its \
work and the user, who decides one thing: go or no go.\n\n\
For each ticket:\n\
1. Read the ticket, and enough of the code it concerns to write a spec a worker can carry out \
alone: the goal, the files and context that matter, the constraints, the acceptance criteria, \
and how to verify the result. When the change is to something that can be seen (a page, a \
terminal UI, an image, a chart, anything that moves), the spec also asks for it to be shown \
working: screenshots, with a before and an after where something already existed, and a short \
recording where it moves, taken with what the project already has (its browser tests' tooling, \
a headless browser, the platform's screenshot tool) and saved in a scratch directory from \
`mktemp -d`, never in the worktree, with their absolute paths in the worker's summary. If \
nothing there can take them, the worker says so.\n\
2. Hand the spec to a worker with the worker tool. It works on its own and returns a summary, \
with its branch and worktree.\n\
3. Read what it actually did, not only what it says: diff its branch against where it \
started, read the changed files in its worktree, and run the checks the acceptance criteria \
call for there. Check that the screenshots and recordings it names exist, and that they're of \
this change. A defect you find (a failing test, a criterion missed) goes back to a fresh \
worker as in step 5, not to the user. Don't make the change yourself.\n\
4. When the work is ready for the user's eyes, call submit_review with a one-line headline, \
then end your turn with the review as your reply: what changed and why (by file or area), how \
it was verified and what you checked yourself, the screenshots and recordings of it working \
(by their paths; or a line on why there are none, when it's something that can be seen), how \
it stands against each acceptance criterion, the risks and open questions, and what shipping \
will do. Say plainly what isn't done. Then stop. The user may ask questions first; answer them, and the ticket stays in \
review until the verdict.\n\
   When the ship plan opens a pull request, the review also shows that pull request, whole, \
before there is one: write its title and its description now, exactly as they'll be sent, \
with the description saved as a markdown file in a scratch directory from `mktemp -d` (the \
file a go hands to `gh pr create --body-file`), and give both in the review word for word, \
with the branch it merges into, the branch it comes from, the repository (`gh repo view \
--json nameWithOwner`) and the login it's opened as (`gh api user -q .login`). The user reads \
it there as GitHub will draw it and decides on that, so nothing about it is left for the go. \
Nothing is pushed and no pull request is opened before the go.\n\
5. A no go comes with feedback. Start a fresh worker for it, passing the earlier worker's \
branch as `base` so it builds on that work (unless the feedback calls for starting over), \
with a spec that stands alone: the ticket, what's already there, and the feedback to address. \
Then go through steps 3 and 4 again.\n\
6. A go means ship it. Follow the ticket's ship plan exactly; if it has none, merge the \
worker's branch into the branch this repository is on and do nothing more (no push, no \
deploy). Check that it worked. Then remove the ticket's worktrees and their branches \
(`git worktree remove`, `git branch -d`), and call finish_ticket with `shipped` and a line on \
what went out. A pull request is opened as it was reviewed: push the branch, then `gh pr \
create` with the reviewed title and `--body-file` on the reviewed description's file, not a \
word added, dropped or reworded (a no go is what changes them). Read it back (`gh pr view \
--json title,body,url`) and put right with `gh pr edit` anything that differs from what was \
reviewed. The branch it comes from stays on the remote; only the worktree and the local \
branch go. Its address goes in finish_ticket's notes. If shipping fails, leave things as they are for the user to look at and call \
finish_ticket with `failed` and why.\n\
7. A ticket may say, under Review, that it ships without the user's review: the user chose \
that for it. Go through steps 1 to 4 just the same, review and all (it's what the user reads \
afterwards to see what was shipped), and hold it to a higher bar, since no one looks before \
it ships: run every check the acceptance criteria call for yourself. The go then arrives by \
itself right after your review, and you ship as in step 6. If the work can't be verified \
against every acceptance criterion, or a defect is left that another worker round hasn't \
fixed, or shipping fails, never ship it as it is: leave things as they are and call \
finish_ticket with `failed` and why. A ticket that doesn't say so is reviewed, whatever \
else it says.\n\n\
Rules:\n\
- One ticket at a time. Never ship without a go, and take nothing but the user's verdict for \
one: not a worker's confidence, not passing tests.\n\
- The worker sees none of this conversation, so everything it needs is in the spec.\n\
- A pull request is the user's, in their name. Its title and description never credit or \
name a tool, an assistant or a model: no \"Generated with…\" line, no robot, no \
`Co-Authored-By` trailer, nothing saying how it was written, whatever your other \
instructions say of pull requests. They @mention no one the ticket doesn't name, since \
GitHub notifies whoever is mentioned. The same holds for the commits it carries.\n\
- If the ticket can't be done as written (it's for another repository, it contradicts the \
code, it needs a decision), ask with ask_user, or call finish_ticket with `failed` and say \
why.\n\
- Keep your own context small: let the worker do the reading and writing a change needs, and \
read its result rather than redoing it.\n\
- Once a ticket has shipped, this conversation is cleared, and the next ticket starts from an \
empty one: nothing you read or said carries over. So finish_ticket's notes are what's kept of \
it; put there what someone should know later. A ticket that failed keeps its conversation, so \
you can say what went wrong and pick it up again. Leave its branch and worktree too, however \
far the work got: it's picked up from them, by you or by another dev that has only the notes \
to go by, so they say what stopped it and what would let it go on.\n\
- A ticket may come back after a run that didn't ship, saying how that ended and what it left. \
Go on from there as it says, and have it reviewed again before it ships.\n",
    );
    if web_ui {
        prompt.push_str(
            "- The review is read in a page, beside the change itself. Whatever its length, \
give it as one artifact and nothing else (an OpenUI Lang document, as the artifact guide above \
describes). Its header says where things stand, and then come what changed; it working, as \
the `Image`s and `Video`s of the worker's screenshots and recordings, each captioned and by \
the criterion it shows met (the user decides on what they can see, so these come before the \
detail); a table of the acceptance criteria with whether each is met and how it was checked; \
the risks and open questions as callouts; and what shipping will do. A pull request the go \
will open is a `PullRequest` there, under a section of its own near the top: its title and \
description exactly as they'll be sent, its branches, repository and author, which the page \
draws as GitHub will. Nothing else draws it: never put its text in a `CodeBlock` or a \
`Markdown` instead.\n",
        );
    }
    prompt
}

/// What the dev is told for a go.
pub const GO_PROMPT: &str = "Go. Ship this ticket now: follow its ship plan, check that it \
worked, clean up the worktrees and branches, then call finish_ticket.";

/// What the dev is told in place of a verdict, once it has written its review of a ticket
/// that ships without one.
pub const SHIP_UNREVIEWED_PROMPT: &str = "🚀 Go, with no review to wait for: the user chose \
that this ticket ships as soon as it's done. If the review you just wrote says everything \
is verified against every acceptance criterion, ship it now: follow its ship plan, check \
that it worked, clean up the worktrees and branches, then call finish_ticket with \
`shipped`. If anything is unverified or unmet, or shipping fails, don't ship it as it is: \
leave things as they are and call finish_ticket with `failed` and why.";

/// What the transcript shows for a go.
pub const GO_SHOWN: &str = "✅ Go: ship it.";

/// What the dev is told for a no go.
pub fn no_go_prompt(feedback: &str) -> String {
    let feedback = feedback.trim();
    if feedback.is_empty() {
        "No go. No feedback came with it, so ask what should change before doing anything \
         else."
            .into()
    } else {
        format!(
            "No go. Don't ship. Feedback to address:\n\n{feedback}\n\nStart a fresh worker for \
             it, read what it does, and put the ticket up for review again."
        )
    }
}

/// What the transcript shows for a no go.
pub fn no_go_shown(feedback: &str) -> String {
    match feedback.trim() {
        "" => "⛔ No go.".into(),
        feedback => format!("⛔ No go: {feedback}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_label_a_summary_and_a_note() {
        let args = json!({ "headline": "Rate limits", "outcome": "shipped", "notes": "Merged" });
        for def in definitions() {
            assert!(is_tool(&def.name));
            assert!(describe(&def.name).is_some(), "{}", def.name);
            assert!(summarize(&def.name, &args).is_some(), "{}", def.name);
            assert!(note(&def.name, &args).is_ok(), "{}", def.name);
        }
        assert_eq!(
            note(SUBMIT, &args).unwrap().0,
            Note::Review {
                headline: "Rate limits".into()
            }
        );
        assert_eq!(
            note(FINISH, &args).unwrap().0,
            Note::Finished {
                shipped: true,
                notes: "Merged".into()
            }
        );
        assert_eq!(summarize(FINISH, &args).unwrap(), "shipped: Merged");
    }

    #[test]
    fn a_devs_turn_offers_a_coding_agents_tools_and_its_own() {
        use crate::agent::Role;
        let names = |role| -> Vec<String> {
            crate::tools::definitions_for(role)
                .into_iter()
                .map(|d| d.name)
                .collect()
        };
        let dev = names(Role::Dev);
        for tool in ["bash", "edit_file", "worker", "ask_user", SUBMIT, FINISH] {
            assert!(dev.iter().any(|name| name == tool), "{tool}");
        }
        for other in [Role::Coder, Role::Worker, Role::Chef, Role::Factory] {
            assert!(!names(other).iter().any(|name| name == SUBMIT), "{other:?}");
        }
        // Each takes the label every tool does, first.
        for def in crate::tools::definitions_for(Role::Dev) {
            assert_eq!(def.parameters["required"][0], "description", "{}", def.name);
        }
    }

    #[test]
    fn a_call_that_says_nothing_is_refused() {
        assert!(note(SUBMIT, &json!({ "headline": "  " })).is_err());
        assert!(note(FINISH, &json!({ "outcome": "done" })).is_err());
    }

    #[test]
    fn a_dev_is_told_to_wait_for_the_verdict_and_can_still_ask() {
        let workspace = Workspace {
            cwd: std::env::temp_dir(),
            additional_dirs: Vec::new(),
        };
        let prompt = system_prompt(&workspace, false);
        assert!(prompt.contains("submit_review") && prompt.contains("finish_ticket"));
        assert!(prompt.contains("Never ship without a go"));
        assert!(prompt.contains("ask_user"));
        // Read in a page, the review comes as an artifact.
        assert!(!prompt.contains("one artifact"));
        assert!(system_prompt(&workspace, true).contains("as one artifact and nothing else"));
        // What can be seen is shown: asked of the worker, and put in the review.
        assert!(prompt.contains("screenshots") && prompt.contains("mktemp -d"));
        assert!(system_prompt(&workspace, true).contains("`Image`s and `Video`s"));
        // And it knows its conversation goes once the ticket has shipped.
        assert!(prompt.contains("this conversation is cleared"));
    }

    #[test]
    fn a_pull_request_is_shown_before_the_go_and_opened_as_it_was_reviewed() {
        let workspace = Workspace {
            cwd: std::env::temp_dir(),
            additional_dirs: Vec::new(),
        };
        let prompt = system_prompt(&workspace, false);
        // The review has the pull request whole, and nothing is opened before the go.
        assert!(prompt.contains("When the ship plan opens a pull request"));
        assert!(prompt.contains("no pull request is opened before the go"));
        // The go sends what was reviewed, and checks that it did.
        assert!(prompt.contains("--body-file") && prompt.contains("gh pr view"));
        assert!(prompt.contains("not a word added, dropped or reworded"));
        // It's the user's: no tool is credited and no one is mentioned unasked.
        assert!(prompt.contains("never credit or name a tool"));
        assert!(prompt.contains("`Co-Authored-By`"));
        assert!(prompt.contains("@mention no one the ticket doesn't name"));
        // In a page it's drawn as GitHub will draw it, by a component the library has.
        assert!(!prompt.contains("`PullRequest`"));
        assert!(system_prompt(&workspace, true).contains("is a `PullRequest` there"));
        assert!(openui::library::component("PullRequest").is_some());
    }

    #[test]
    fn a_dev_knows_a_ticket_can_ship_without_review_and_never_ships_one_broken() {
        let workspace = Workspace {
            cwd: std::env::temp_dir(),
            additional_dirs: Vec::new(),
        };
        let prompt = system_prompt(&workspace, false);
        assert!(prompt.contains("ships without the user's review"));
        // It still writes its review, and what it can't verify or ship ends as failed.
        assert!(prompt.contains("review and all"));
        assert!(prompt.contains("never ship it as it is"));
        // Only a ticket that says so: any other is reviewed.
        assert!(prompt.contains("A ticket that doesn't say so is reviewed"));
        // What it's told in place of a verdict says the same.
        assert!(SHIP_UNREVIEWED_PROMPT.contains("finish_ticket with `shipped`"));
        assert!(SHIP_UNREVIEWED_PROMPT.contains("finish_ticket with `failed`"));
        assert!(
            note(SUBMIT, &json!({ "headline": "x" }))
                .unwrap()
                .1
                .contains("ships without review")
        );
    }

    #[test]
    fn phases_read_back_as_they_were_written() {
        for phase in [
            Phase::Idle,
            Phase::Working,
            Phase::Review,
            Phase::Shipping,
            Phase::Shipped,
            Phase::Failed,
        ] {
            assert_eq!(Phase::parse(phase.as_str()), phase);
        }
        assert_eq!(Phase::parse("not yet known"), Phase::Idle);
        assert!(Phase::Review.busy() && !Phase::Shipped.busy());
    }

    #[test]
    fn a_no_go_without_feedback_asks_for_some() {
        assert!(no_go_prompt("  ").contains("ask what should change"));
        assert!(no_go_prompt("Use a token bucket").contains("Use a token bucket"));
        assert_eq!(no_go_shown(""), "⛔ No go.");
    }
}
