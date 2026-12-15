//! What tamale asks GitHub about pull requests, through the `gh` CLI and whoever it's signed
//! in as.
//!
//! This is the only place `gh` is run for pull requests, and it only reads. That isn't left
//! to its callers: what can be asked is a [`Read`], which is a GraphQL query or a `GET` and
//! has no way to say anything else, and [`Read::command`] refuses a document that isn't a
//! query before anything runs. There's no comment, review, approval, label or merge here to
//! call by mistake, and nothing that marks a notification as read: what's been looked at is
//! kept on this machine alone.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

/// How long GitHub gets to answer.
const TIMEOUT: Duration = Duration::from_secs(45);

/// One thing to ask of GitHub.
#[derive(Clone, Debug, PartialEq)]
pub enum Read {
    /// A GraphQL query, with its variables.
    Query { query: String, variables: Value },
    /// The commit two others last shared, which a pull request is read from.
    MergeBase {
        repo: String,
        base: String,
        head: String,
    },
    /// The teams the user is in, as `org/team`.
    Teams,
}

/// A `gh` command: its arguments, and what goes in on stdin.
#[derive(Debug, PartialEq)]
pub struct Command {
    pub args: Vec<String>,
    pub input: Option<String>,
}

impl Read {
    /// The command that asks it, or why it won't be asked.
    pub fn command(&self) -> Result<Command, String> {
        let get = |path: String, jq: &str| Command {
            args: ["api", "--method", "GET", &path, "--jq", jq]
                .map(String::from)
                .to_vec(),
            input: None,
        };
        match self {
            Read::Query { query, variables } => {
                if !only_reads(query) {
                    return Err("tamale only reads from GitHub.".into());
                }
                Ok(Command {
                    args: ["api", "graphql", "--input", "-"]
                        .map(String::from)
                        .to_vec(),
                    input: Some(json!({ "query": query, "variables": variables }).to_string()),
                })
            }
            Read::MergeBase { repo, base, head } => {
                if !is_repo(repo) || !is_sha(base) || !is_sha(head) {
                    return Err(format!(
                        "{repo} {base}...{head} isn't something to compare."
                    ));
                }
                Ok(get(
                    format!("repos/{repo}/compare/{base}...{head}?per_page=1"),
                    ".merge_base_commit.sha",
                ))
            }
            Read::Teams => Ok(get(
                "user/teams?per_page=100".into(),
                r#"[.[] | .organization.login + "/" + .slug]"#,
            )),
        }
    }
}

/// Whether a GraphQL document does nothing but read: every operation in it is a `query`.
/// Names and strings are left out of it, so a pull request called "mutation" is no matter.
pub fn only_reads(document: &str) -> bool {
    let mut words = Vec::new();
    let mut depth = 0usize;
    let mut word = String::new();
    let mut quoted = false;
    for c in document.chars() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => continue,
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            c if c.is_alphanumeric() || c == '_' => {
                if depth == 0 {
                    word.push(c);
                }
                continue;
            }
            _ => {}
        }
        if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
    }
    words.first().is_some_and(|first| first == "query")
        && !words.iter().any(|w| w == "mutation" || w == "subscription")
}

/// Whether `repo` is a repository as GitHub names one, `owner/name`, and so is safe to put
/// in a path.
pub fn is_repo(repo: &str) -> bool {
    let part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    repo.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

pub fn is_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Where `gh` is. An app opened from the Finder has a shorter `PATH` than a shell does, so
/// the places it's usually installed are looked in as well.
pub fn program() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from))
        .chain(home.map(|home| home.join(".local/bin")))
        .map(|dir| dir.join("gh"))
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("gh"))
}

/// Asks GitHub, and gives what it said.
pub async fn ask(read: Read) -> Result<Value, String> {
    let command = read.command()?;
    let mut child = tokio::process::Command::new(program())
        .args(&command.args)
        // Nobody is there to answer a question of gh's.
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                "The gh CLI isn't installed. Get it from https://cli.github.com, then run \
                 `gh auth login`."
                    .to_string()
            }
            _ => format!("Couldn't run gh: {e}"),
        })?;
    if let Some(mut stdin) = child.stdin.take()
        && let Some(input) = &command.input
    {
        let _ = stdin.write_all(input.as_bytes()).await;
    }
    let out = tokio::time::timeout(TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "GitHub took too long to answer.".to_string())?
        .map_err(|e| format!("Couldn't run gh: {e}"))?;
    answer(
        &read,
        &String::from_utf8_lossy(&out.stdout),
        &String::from_utf8_lossy(&out.stderr),
        out.status.success(),
    )
}

/// What `gh` printed, read. A query can come back with errors beside what it did find (one
/// repository of several that's gone, a team that can't be seen), for which gh says it
/// failed: what was found still counts.
fn answer(read: &Read, stdout: &str, stderr: &str, ok: bool) -> Result<Value, String> {
    match read {
        Read::Query { .. } => {
            let reply: Value = serde_json::from_str(stdout).unwrap_or_default();
            let data = &reply["data"];
            if data.as_object().is_some_and(|d| !d.is_empty()) {
                return Ok(data.clone());
            }
            Err(match reply["errors"][0]["message"].as_str() {
                Some(message) => format!("GitHub said: {message}"),
                None => why(stderr),
            })
        }
        _ if !ok => Err(why(stderr)),
        Read::MergeBase { .. } => Ok(json!(stdout.trim())),
        Read::Teams => serde_json::from_str(stdout).map_err(|e| format!("gh's answer: {e}")),
    }
}

/// What went wrong, as something to do about it where there is.
fn why(stderr: &str) -> String {
    let said = stderr.trim();
    if said.contains("gh auth login") || said.contains("HTTP 401") {
        return "gh isn't signed in to GitHub. Run `gh auth login`.".into();
    }
    if said.contains("error connecting") || said.contains("dial tcp") {
        return "GitHub can't be reached right now.".into();
    }
    match said.lines().next() {
        Some(line) => line.trim_start_matches("gh: ").to_string(),
        None => "gh didn't say what went wrong.".into(),
    }
}

/// What a list shows of a pull request.
const LIGHT: &str = "fragment Light on PullRequest {
  id number title url isDraft state createdAt updatedAt mergedAt closedAt
  repository { nameWithOwner }
  author { login }
  baseRefName headRefName baseRefOid headRefOid
  additions deletions changedFiles reviewDecision
  labels(first: 6) { nodes { name } }
  commits(last: 1) { totalCount nodes { commit { statusCheckRollup { state } } } }
}";

/// How many pull requests each question brings back.
const EACH: usize = 50;
/// How many are read in full, or looked at again, in one query.
pub const BATCH: usize = 20;

/// Everything open that has to do with the user, and what's open in `repos`.
pub fn find(repos: &[String]) -> Read {
    let open = "is:pr is:open archived:false sort:updated-desc";
    let mut variables = json!({
        "requested": format!("review-requested:@me {open}"),
        "mentioned": format!("mentions:@me {open}"),
        "mine": format!("author:@me {open}"),
        "involved": format!("involves:@me {open}"),
    });
    let mut takes = String::new();
    let mut asks = String::new();
    for (i, repo) in repos.iter().filter(|repo| is_repo(repo)).enumerate() {
        let (owner, name) = repo.split_once('/').unwrap_or_default();
        variables[format!("o{i}")] = json!(owner);
        variables[format!("n{i}")] = json!(name);
        takes.push_str(&format!(", $o{i}: String!, $n{i}: String!"));
        asks.push_str(&format!(
            "  r{i}: repository(owner: $o{i}, name: $n{i}) {{ nameWithOwner pullRequests(states: \
             OPEN, first: {EACH}, orderBy: {{field: CREATED_AT, direction: DESC}}) {{ nodes {{ \
             ...Light }} }} }}\n"
        ));
    }
    let searches: String = ["requested", "mentioned", "mine", "involved"]
        .iter()
        .map(|name| {
            format!(
                "  {name}: search(type: ISSUE, query: ${name}, first: {EACH}) {{ nodes {{ \
                 ...Light }} }}\n"
            )
        })
        .collect();
    Read::Query {
        query: format!(
            "query Find($requested: String!, $mentioned: String!, $mine: String!, $involved: \
             String!{takes}) {{\n  viewer {{ login }}\n{searches}{asks}}}\n{LIGHT}"
        ),
        variables,
    }
}

/// These pull requests again, by GitHub's ids for them: ones that are kept and nothing
/// above found, because they were merged, closed, or the user is no longer asked.
pub fn look(ids: &[String]) -> Read {
    Read::Query {
        query: format!("query Look($ids: [ID!]!) {{ nodes(ids: $ids) {{ ...Light }} }}\n{LIGHT}"),
        variables: json!({ "ids": ids }),
    }
}

/// One pull request by its number, for an address that's typed in.
pub fn one(repo: &str, number: u64) -> Read {
    let (owner, name) = repo.split_once('/').unwrap_or_default();
    Read::Query {
        query: format!(
            "query One($owner: String!, $name: String!, $number: Int!) {{ repository(owner: \
             $owner, name: $name) {{ pullRequest(number: $number) {{ ...Light }} }} }}\n{LIGHT}"
        ),
        variables: json!({ "owner": owner, "name": name, "number": number }),
    }
}

/// Whether a repository is there to follow.
pub fn repository(repo: &str) -> Read {
    let (owner, name) = repo.split_once('/').unwrap_or_default();
    Read::Query {
        query: "query Repo($owner: String!, $name: String!) { repository(owner: $owner, name: \
                $name) { nameWithOwner } }"
            .into(),
        variables: json!({ "owner": owner, "name": name }),
    }
}

/// What was said and done on these pull requests.
pub fn read(ids: &[String]) -> Read {
    Read::Query {
        query: "query Read($ids: [ID!]!) {
  nodes(ids: $ids) { ... on PullRequest {
    id body author { login }
    reviewRequests(first: 20) { nodes { requestedReviewer { ... on User { login } ... on Team { slug organization { login } } } } }
    comments(last: 60) { nodes { url body createdAt author { login } } }
    reviews(last: 40) { nodes { url body state submittedAt author { login } } }
    reviewThreads(last: 50) { nodes { isResolved path line comments(first: 30) { nodes { url body createdAt author { login } } } } }
    recent: commits(last: 30) { nodes { commit { oid messageHeadline committedDate author { name user { login } } } } }
  } }
}"
        .into(),
        variables: json!({ "ids": ids }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything that can be asked, with names nobody should have put in them.
    fn all() -> Vec<Read> {
        let ids = vec!["PR_1".to_string()];
        vec![
            find(&["a/b".into(), "c/d".into()]),
            look(&ids),
            read(&ids),
            one("a/b", 7),
            repository("a/b"),
            Read::MergeBase {
                repo: "a/b".into(),
                base: "a".repeat(40),
                head: "b".repeat(40),
            },
            Read::Teams,
        ]
    }

    #[test]
    fn nothing_that_can_be_asked_writes() {
        for read in all() {
            let command = read.command().unwrap();
            assert_eq!(command.args[0], "api", "{command:?}");
            match &read {
                Read::Query { query, .. } => {
                    assert_eq!(command.args[1..], ["graphql", "--input", "-"]);
                    assert!(only_reads(query), "{query}");
                }
                // Said outright: gh makes it a POST by itself once there's a field.
                _ => {
                    assert_eq!(command.args[1..3], ["--method", "GET"]);
                    assert!(command.input.is_none());
                }
            }
            for flag in ["-f", "-F", "--field", "--raw-field", "-X"] {
                assert!(!command.args.iter().any(|a| a == flag), "{command:?}");
            }
        }
    }

    #[test]
    fn a_document_that_would_change_something_is_refused() {
        let asks = |query: &str| {
            Read::Query {
                query: query.into(),
                variables: json!({}),
            }
            .command()
        };
        for bad in [
            "mutation { addComment(input: {}) { clientMutationId } }",
            "  mutation Approve($id: ID!) { addPullRequestReview(input: {}) { x } }",
            "query A { viewer { login } } mutation B { closePullRequest(input: {}) { x } }",
            "query A { viewer { login } }\nsubscription C { x }",
            "{ viewer { login } }",
            "",
        ] {
            assert!(asks(bad).is_err(), "{bad}");
        }
        // Its name in a string or a field is only a name.
        assert!(asks("query A { search(query: \"mutation }\") { mutation } }").is_ok());
    }

    #[test]
    fn only_a_repository_and_two_commits_go_into_a_path() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let compare = |repo: &str, base: &str| {
            Read::MergeBase {
                repo: repo.into(),
                base: base.into(),
                head: b.clone(),
            }
            .command()
        };
        assert!(compare("bigmah/tamale", &a).is_ok());
        for repo in ["../user", "a/b/c", "a", "a/..", "a/b?x=1", "a/b#1", ""] {
            assert!(compare(repo, &a).is_err(), "{repo}");
        }
        assert!(compare("a/b", "main").is_err());
    }

    #[test]
    fn what_was_found_counts_though_something_else_was_not() {
        let query = look(&["x".into()]);
        let said = r#"{"data":{"viewer":{"login":"me"},"r0":null},"errors":[{"message":"Could not resolve to a Repository"}]}"#;
        let found = answer(&query, said, "gh: Could not resolve", false).unwrap();
        assert_eq!(found["viewer"]["login"], "me");
        // Nothing found: why, in GitHub's words, or what to do about it.
        let none = r#"{"data":null,"errors":[{"message":"API rate limit exceeded"}]}"#;
        assert_eq!(
            answer(&query, none, "", false).unwrap_err(),
            "GitHub said: API rate limit exceeded"
        );
        let out = "To get started with GitHub CLI, please run:  gh auth login";
        assert!(
            answer(&query, "", out, false)
                .unwrap_err()
                .contains("`gh auth login`")
        );
        assert_eq!(
            answer(&Read::Teams, "", "gh: Not Found (HTTP 404)\n", false).unwrap_err(),
            "Not Found (HTTP 404)"
        );
    }
}
