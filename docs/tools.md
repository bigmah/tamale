# Tools

| Tool | Purpose |
| --- | --- |
| `read_file`, `list_dir` | Read numbered lines and list a directory |
| `write_file`, `edit_file` | Create files or replace exact text |
| `grep` | Search contents with a regex or literal, file glob filter, case folding, and context lines |
| `glob` | Find files by pattern, e.g. `**/*.rs` or `src/*.{rs,toml}` |
| `web_search` | Search the web and return titles, URLs, and snippets |
| `web_fetch` | Read a URL as numbered text, with extracted links and line pagination |
| `bash` | Run builds, tests, git, and other shell commands |
| `agent` | Hand a self-contained task to a subagent and get back its report |
| `worker` | Hand a spec to a separate session that works on it in a git worktree, and get back its summary |
| `ask_user` | Ask you 1–4 multiple-choice questions and wait for your answers |
| `artifact` | Show you an [artifact](web.md#artifacts): a page of its own in the conversation, drawn from an OpenUI Lang document |

`grep` and `glob` are built into the binary; no `rg` installation is needed. They
respect `.gitignore`, `.ignore`, and global Git ignores, skip hidden files, and
don't follow directory symlinks. Set `include_hidden: true` to include hidden files,
or `respect_ignore: false` to search ignored files; `.git` is always excluded.
Patterns with `/` are relative to `path` (default `.`); patterns without `/` match
basenames at any depth. `grep` supports `output_mode: "content"` (default),
`"files_with_matches"`, or `"count"` (matching lines per file). Its regex syntax is
[Rust regex](https://docs.rs/regex/latest/regex/#syntax), without lookaround or
backreferences; `fixed_strings: true` searches literal text. It skips binary files
and files over 2 MiB. Both tools default to 200 results (maximum 2000), bound output
and search time, and report when results are limited or files cannot be read.

Web search uses DuckDuckGo's HTML results without an API key. DuckDuckGo may rate
limit or return a bot challenge; this produces an explicit tool error. For the
[Brave Search API](https://api-dashboard.search.brave.com/documentation/quickstart),
set a key before starting the agent:

```sh
export BRAVE_SEARCH_API_KEY=...
```

When set, the key selects Brave; provider errors are returned directly. Search
defaults to 5 results (maximum 20). `web_fetch` supports HTTP(S) HTML, plain text,
JSON, and XML, follows up to 5 redirects, and returns 200 lines by default (maximum
2000); use `offset` and `limit` to read more. Web requests time out after 30 seconds
and downloads are capped at 2 MiB. It doesn't execute JavaScript, authenticate to
sites, or extract PDFs. Search queries go to the selected provider and fetched URLs
go to their destination servers. Web content is marked as untrusted reference data,
and the agent is instructed to cite source URLs.

`web_fetch` won't read link-local addresses, where cloud providers keep machines' credentials,
whether by address, by a name that resolves there or by a redirect. A page on the web can't
redirect it to this machine or its network either. Local servers stay reachable when asked for
directly, as `http://localhost:3000` is.

`artifact` is how a session shows an [artifact](web.md#artifacts) when its replies aren't
written for the web UI, so that asking for one (the sparkle button does) gets one in any
session you can talk to: one opened in the desktop app or from the hub, a dev, the factory,
a chef, the pull request inbox. Called without a document it answers with the artifact
guide, which such a session's instructions don't carry; called with one it checks it, and
either shows it in the conversation, where every viewer draws it as it draws an artifact a
reply carried, or answers with what's wrong in it so the model can fix that and call again.
Nothing is shown that can't be read. A session started with `/web` has the guide in its
instructions and writes its artifacts into its replies, where you watch them being drawn;
it has the tool too, and is told not to use both. It reads and writes nothing, so it's
never asked about, and [`read-only` mode](permissions.md) allows it.

## Subagents

The `agent` tool starts a subagent: a fresh agent on the current backend (API, Claude
Code, Codex or Antigravity) and model, with the same system prompt and tools, but none of the
conversation. The model writes it a standalone task; the subagent works until done and
only its final report comes back as the tool result, so the files and output it went
through don't fill the main context. The model is told to use it for broad searches,
investigations across many files, or well-described side tasks, not for a few calls it
could make itself.

- Its steps appear in the chat as they happen, marked `↳`; its text and history stay
  out of the conversation.
- It shares the turn's permission mode, rules and approval prompts, and its file
  changes are part of the turn's checkpoint, so `/undo` reverts them too. Starting one
  needs no approval itself; `deny = ["agent"]` turns subagents off.
- Subagents can't start subagents, and they run one at a time. Their usage counts in
  the session totals but not in the context meter. Esc stops them with the turn.

## Workers

The `worker` tool hands a spec to a **worker**: a separate tamale session that carries it out
on its own, in a git worktree on a branch of its own, and reports back when it's done. Where a
subagent investigates and reports, a worker makes a change for the caller to review and merge.

1. tamale makes the branch `tamale/<name>` from `HEAD` (so the worker doesn't get uncommitted
   changes) and its worktree in `.tamale/worktrees/<name>` under the repository's root. That
   path is added to `.git/info/exclude`, so it stays out of `git status`. With `base`, the
   branch starts from that branch or commit instead: an earlier worker's branch, say, to
   build on its work.
2. It starts a background session there, on the caller's backend, login, model, effort and
   permission mode, with the spec as its first prompt. The worker's instructions differ from a
   normal session's: it can't ask questions (it makes assumptions and notes them), it stays in
   its worktree, it commits its work to its branch, and its last message is a summary.
3. The call waits. The chat shows `↳ Worker <id> is working…`, and the worker is an ordinary
   background session meanwhile: `/sessions` or `tamale attach <id>` watches it, and answers
   its approval prompts if its permission mode asks (the chat says when it's waiting). It
   says which session started it (`parent` in `tamale ls --json`), so
   [the desktop app](web.md#the-session-list) lists it under that one; started by a session
   that's on your [hub](remote-access.md), it's on the hub too, for as long as it works.
4. When its turn ends, the worker hands back its summary and exits, and stays saved. The tool's
   result has the summary, the branch's commits, anything left uncommitted, and the diff stat,
   with the commands to review (`git diff`), merge (`git merge tamale/<name>`) or drop it.

- Starting a worker is asked about like `bash` in `ask` and `accept-edits` modes, and refused in
  `read-only`; `deny = ["worker"]` turns workers off.
- One runs at a time. Workers can't start workers, and neither can subagents, `-p` runs or
  the chef.
- `Esc` on the caller's turn stops the worker. Its worktree and branch stay. Interrupting the
  worker itself hands back what it has so far, and leaves it open for whoever took over.
- Worktrees and branches aren't removed for you: `git worktree remove` and `git branch -D` do
  that once you've merged or dropped them.
- A worker asked for screenshots or a recording of its change keeps them out of the change:
  in a scratch directory outside its worktree, with their paths in its summary, so the
  caller can show them (see [Pictures and recordings](web.md#pictures-and-recordings)).

A [dev](factory.md) is a session built around this tool: it turns a ticket into a spec, has
a worker carry it out, reads the result, and ships it on your go. It has two tools of its
own besides a coding agent's: `submit_review` puts the work up for your verdict, and
`finish_ticket` records how the ticket ended.

## Tickets

`create_tickets` writes tickets onto this machine's [factory](factory.md) board, from any
session or dev: ask for "a ticket for that", or hand it a larger directive ("turn this plan
into tickets") and it splits it into tickets with the context from the conversation and the
code. Each has a title, `details`, acceptance criteria, a ship plan, its repositories (this
one when it names none), a project and an effort. They go in the backlog, or picked up
with `status: "ready"`; nothing starts until you start it from the board.

Two more tools read and change what's there:

- `read_tickets` lists the board (each ticket's id, status, title, project and dev, or only
  those in a `status`; `trash` lists the trash), or with `ticket` reads one in full: its
  description, acceptance criteria, ship plan, and its review once it's up.
- `edit_ticket` changes a ticket: its `ticket` id and only the fields to replace (`title`,
  `project`, `repos`, `effort`, `details`, `acceptance`, `ship_plan`), or a `status` of
  `backlog`, `ready` or `done`. The rest stays as it was. It doesn't start a ticket, give a
  verdict or delete one: those are yours, on the board.

A ticket may also carry `skip_review: true`: it [ships without
review](factory.md#shipping-without-review), as soon as its dev is done. That's your choice
for a ticket, not the model's: `create_tickets` and `edit_ticket` are told to set it only
when you asked for it of that ticket, and `read_tickets` says which tickets have it. It
can't be changed while a dev has the ticket.

How they're carried out and what they ask:

- With the factory running, they're asked of it as its page asks, so the board shows the
  change at once. Without it, they read and write its board for when it starts.
- `create_tickets` and `edit_ticket` are asked about in `ask` mode, like an edit, and
  refused in `read-only`. `read_tickets` never asks. Workers have none of them.
- `tamale tickets` does the same for a script:

| | |
| --- | --- |
| `tamale tickets add` | Writes the tickets on stdin: a JSON array of them, or `{"tickets": [...], "status": "ready"}`. `"skip_review": true` on one has it ship without review |
| `tamale tickets list [status]` | Lists the board, or the tickets in a status (`trash` for the trash) |
| `tamale tickets show <id>` | Prints one ticket in full, with whether it waits for your review, and the dev's review once it's up |
| `tamale tickets edit <id>` | Changes one: a JSON object on stdin with the fields to replace (`"skip_review"`: `true` or `false`) |
| `tamale tickets rm <id>` | Moves one to the board's trash, where it stays 30 days |

```sh
echo '[{"title": "Rate limits on search", "details": "…", "repos": ["~/dev/api"]}]' | tamale tickets add
tamale tickets list ready
echo '{"effort": "S", "status": "ready"}' | tamale tickets edit T-3
```

## Questions

When the model needs a decision only you can make, it calls `ask_user` with 1–4 questions,
each with 2–6 options (single or multiple choice). The terminal shows them in a popup:

- `↑`/`↓` move, `Enter` or a number picks an option; on a multiple-choice question `Space`
  or a number toggles options and `Enter` confirms.
- The last option, **Type something else…**, takes your own answer instead (or as well).
- With several questions, `←`/`→` or `Tab` go between them, and a review page sends them all.
  `Esc` interrupts the turn.

The web UI and the iPhone app show the same questions as a card to click or tap through (in
the browser, `1`–`9`, `⏎` and `←`/`→` work too when you're not typing). A message you send
instead also answers them, which is how it works when driving a session from another terminal. Subagents and `-p` runs can't ask; they're told to make an assumption and say so.
`deny = ["ask_user"]` turns questions off.

Every tool call carries a short model-written `description` ("Find where tool calls are
rendered"). The chat shows that as the step's label, with the raw call dimmed after it, so a
run of tool calls reads as a sequence of steps. Long runs are collapsed to the last 5 steps.
`/verbose` shows every step, the full call and its output.

`bash` runs `sh -c` in its own process group with stdout and stderr on one pipe, so their
lines stay in order. A timeout (`timeout_secs`, default 120) stops the command and every
process it started (SIGTERM, then SIGKILL after 2 seconds) and returns the output printed so
far; interrupting the turn with `Esc` kills the group too. Background processes a finished
command leaves running (`server &`) keep running; their later output isn't captured.

Output over 30,000 characters keeps its first third and last two thirds (where compiler
errors and test summaries usually are), with a marker in between. The full output is
saved to `~/.cache/tamale/out/` (`$XDG_CACHE_HOME/tamale/out`) and the marker gives its
path, so the agent can `read_file` or `grep` it. Saved outputs older than 7 days are deleted.
Only you can read them.
