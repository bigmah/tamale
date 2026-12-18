# Pull requests

`tamale prs` is an inbox for the pull requests on GitHub that have to do with you. Each one
opens with its conversation, its change in the [code view](diff-viewer.md), and a reviewer
that has read the code and answers questions about it.

```sh
tamale prs
```

That starts it, or goes back to it if it's running: a machine has one. Inside any session,
`/prs` does the same. The inbox is in the web UI (`/web` in the session, or its row in the
desktop app or on your hub). In the desktop app, the pull request button on this machine's
card (File → Open Pull Requests, ⇧⌘P) goes straight there. A terminal shows the list beside
the conversation.

It needs [`gh`](https://cli.github.com), signed in (`gh auth login`), and `git`. It sees
what that login sees.

## It only reads

Nothing here writes to GitHub: no comments, reviews, approvals, labels, merges or pushes,
and no notification is marked as read. Where there's something to write, there's a link:
**Open on GitHub**. The button beside it copies that link.

That isn't left to an agent's good manners:

- `gh` is run in one place, which can ask three things: a GraphQL query, a comparison of two
  commits, and the teams you're in. A request that isn't a query is refused before `gh`
  starts.
- Code comes by `git fetch` into a repository of tamale's own, which has no remote to push
  to. Your clones aren't touched.
- Neither agent here has a shell, a way to the web or `gh`.

What you've looked at, watch and ignore is kept on this machine, in `prs/prs.json` beside
the saved [sessions](sessions.md).

## The inbox

tamale looks at GitHub about every 75 seconds (less often while it can't be reached), and
when you press ⟳. It finds the pull requests you opened, are asked to review, are tagged on
or took part in, and everything open in the repositories you **follow**. Type `owner/name`
in the box at the top to follow a repository (up to 30), or a pull request's address to add
just that one.

| Section | What's in it |
| --- | --- |
| **Watching** | The ones you chose to watch, whatever else is true of them. Your own are watched from the start. |
| **Needs you** | In red: something on it asks for you, and you haven't chosen to watch or ignore it yet. Your review is asked for (or your team's), someone tagged you or a team of yours, someone answered a thread you're in, or your reviewer here has answered. |
| **New** | Came in since you last looked. **Mark all as seen** moves them to Open. |
| **Open** | The rest. |
| **Merged or closed lately** | Kept for 14 days. Folded. |
| **Ignored** | Folded. |

What was already open when tamale first looked, or when you first followed a repository,
isn't new: it goes to Open.

Each row says what happened in a pill (**@ ann-lee tagged you: can you check the key?**),
with the size, the checks, and whether it's approved. Click a repository's name at the top
to list only its pull requests.

Go through **Needs you** and choose for each: **Watch** moves it to Watching, **Ignore** puts
it away. Opening one isn't choosing, so it stays there until you do, or until you've answered
on GitHub. One that was merged or closed only stays until you've looked at it.

Once you've chosen, it doesn't come back to Needs you, even if you're tagged on it again. In
Watching, its row says what's new since you last opened it. Press the same button again to
take the choice back.

How many need you, which is how many are still to be chosen about, is also on the session's row in the desktop app and on your hub, which
marks it as waiting, and in the browser tab's title when one comes up while you're away.

## Reading one

Click a row. On the left is what was said: the description and comments drawn as GitHub draws
them, reviews, commits, and the threads on lines of code. What's new since you last opened it
is listed first and marked **New**, and what tags you is in red. On the right is the change
in pullspace: the diff, the files around it, search and go to definition. Click a thread's
`src/limit.rs:24` to go to that line.

| Key | Does |
| --- | --- |
| `←` `→` (or `k` `j`) | The one before, the one after |
| `w`, `i` | Watch, ignore |
| `Esc` | Back to the inbox |

**Review**, side by side and **Change** choose what's shown. Opening one marks it as looked
at here. Pictures in a description are links: the page loads nothing from elsewhere.

The code is fetched the first time you open one: only the two commits it's between, without
the history, so a large repository takes seconds. It's fetched again after a push.

## Its reviewer

**Review it** has an agent read the whole change and the code it touches, then write it up as
an artifact: what changes, the risks with the worst first (each with where it is and what
would set it off), what the tests leave out, where to look closely yourself, what's still
open in the conversation, and comments you could leave, ready to copy.

**Pattern audit**, beside it, asks something narrower: does the change do things the way the
rest of the code does? The reviewer finds the code nearby that already does the same kind of
thing and writes up, as an artifact, where the change departs from it, the most out of place
first (what the code does, with an example, against what the change does, and whether the
departure looks deliberate), anything weird in it whether or not there's a pattern for it
(reinvented helpers, odd dependencies, dead code, changes unrelated to what it says it does),
what fits well, and comments you could leave.

Or ask it something in the box. **Ask** in the code view quotes the line or selection you're
on into the question. It remembers what was said about that pull request; **Start over**
clears that. **Stop** stops it and puts your question back in the box. An answer about an
earlier commit says so once there's been a push.

A review runs on the session's backend, model and effort, and costs what reading that much
code costs. Nothing is reviewed unless you ask.

The text and code of a pull request were written by someone else, possibly for an agent to
read. So its reviewer gets four tools (`read_file`, `list_dir`, `grep` and `glob`), which
reach that pull request's files and nothing else on this machine. Nothing it checks out runs:
no hooks, filters or builds. That also means it can't run the tests, and says what it
couldn't settle by reading.

## Asking about all of them

The session has an agent of its own: "what needs me?", "ignore the renovate ones", "have
#412 reviewed and tell me the worst of it".

| Tool | What it does |
| --- | --- |
| `list_pull_requests` | The inbox, or one repository's part of it |
| `read_pull_request` | One in full: its description, conversation and what its reviewer said |
| `ask_reviewer` | Asks one's reviewer, or has it reviewed |
| `mark_pull_request` | Watches or ignores one, on this machine |
| `follow_repository` | Follows a repository, or stops |

None of them writes to GitHub, and it has no others.
