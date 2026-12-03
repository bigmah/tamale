# The factory

The tamale factory runs a board of tickets and the devs that work them. You write what you
want built as tickets, hand each to a **dev**, and decide one thing per ticket: **go** or
**no go**.

```sh
tamale factory
```

That starts the factory, or goes back to it if it's running. Inside any session, `/factory`
does the same. Its board is in the web UI: `/web` in the factory, or its row in the desktop
app or on your hub.

Three kinds of session take part:

| | What it does | Started by |
| --- | --- | --- |
| **Factory** | Keeps the board: tickets, the devs, who has what. Its agent writes tickets and answers questions about the work. | `tamale factory`, `/factory` |
| **Dev** | Takes one ticket at a time and sees it through: has a worker make the change, reads the result, puts it up for review, and ships it on a go. | `tamale dev`, `/dev [dir]`, or the board |
| **Worker** | Makes the change, alone, in a git worktree on a branch of its own, and reports back (see [Workers](tools.md#workers)). | A dev, for each round |

The dev is the gatekeeper between a worker's output and you. Its own conversation stays
small however large the change, because the reading and writing happen in the worker.

## A ticket's life

```
backlog → ready → working → review → shipping → done
                     ↑          │
                     └─ no go ──┘        (or: failed)
```

1. **Write it.** A ticket has a title, a project, the repositories it touches, an effort
   (S, M or L), a description, acceptance criteria, and a ship plan. The dev gets the
   ticket as written and nothing else, so say what it needs to know. The ship plan is
   exactly what a go does: "merge into main and push", "run `./deploy.sh` and check the
   site", "open a pull request". With no ship plan, a go merges the work into the
   repository's branch and stops there: nothing is pushed or deployed.
2. **Pick it up and give it to a dev.** Moving a ticket to In progress makes it *ready*.
   Assign it to a dev on the board.
3. **Start it.** That sends the ticket to its dev. Nothing starts on its own.
4. **The dev works.** It reads the ticket and the code, writes a spec, and hands it to a
   worker. When the worker is done the dev reads the diff, runs the checks the acceptance
   criteria call for, and sends defects back to a fresh worker without bothering you.
5. **Review.** The dev puts the work up with a review: what changed, how it was verified,
   how it stands against each acceptance criterion, the risks, and what shipping will do.
   The ticket moves to Review and waits for you.
6. **Your verdict.**
   - **Go**: the dev carries out the ship plan, checks it worked, removes the ticket's
     worktrees and branches, and the ticket is done.
   - **No go**, with feedback: a fresh worker takes it on, building on the earlier one's
     branch unless your feedback calls for starting over, and it comes back for another
     round. The review always covers the whole change since the ticket began.
7. **Failed** means the dev couldn't do the ticket or couldn't ship it, and says why. It
   leaves things as they are. Start it again, or send it back to the backlog.

A dev moves its ticket from *working* on. Before that, and once it's done or failed, you
move it. **Take back** stops a dev and makes its ticket ready again.

## The board

The factory's page has the chat on one side and the board on the other (the switch in the
top bar shows either alone; `⌘B` flips between them).

- **Columns**: Backlog, In progress, Review, Done. Drag a card between Backlog, In progress
  and Done, or use the buttons on it. A ticket only reaches Review through a dev.
- **Cards** say where a ticket is, who has it, and the latest word on it. A ready card has
  the dev picker and **Start**. A working one shows what its dev is doing now.
- **+ Ticket** opens the form. Click a ticket that hasn't started to change it.
- **Devs**, along the bottom: each dev, whether it can be reached, and what it's on. Click
  for the list, where you take on a running dev, start one in a repository on this
  machine, or remove one from the board (its session keeps running).

### Reviewing

Click **Review** on a ticket in the Review column. One screen has everything the verdict
needs:

- **The review**, as the dev wrote it, with its artifact drawn as in any session.
- **The change**, beside it: the code view (pullspace) on what the dev's branch has
  committed since the ticket began, which is what a go ships. On a narrow screen, the
  **Review / Change** switch shows one at a time. This needs the dev to run on the same
  machine as the factory; for a dev elsewhere, open the dev's own session to read the code.
- **Ask the dev**: a question its agent answers from its whole conversation, without the
  question joining it, so asking doesn't disturb the ticket. Answers show under the review.
- **Go** asks once more before it ships. **No go…** takes your feedback first.

Earlier no goes stay listed with the review, so you can see what you asked for.

## Devs

A dev is a tamale session in a repository, and works in that repository: start one in each
that tickets are for.

```sh
cd ~/dev/api && tamale dev      # or /dev in a session there, or /dev ~/dev/api from anywhere
```

Or let the board start one (**Devs → Start one on this machine**), or ask the factory to
("start a dev in ~/dev/api").

A dev works without a factory too. Type or paste a ticket into it, and it follows the same
loop with you in its own session:

- In the terminal, a line above the prompt says where the ticket is. `/go` ships what's
  up for review, and `/nogo <feedback>` sends it back.
- In its page, the verdict is a card above the prompt, its ticket is in the top bar, and
  the code view reads the worker's branch while the ticket is open.

`tamale dev -c` starts a dev again on its last conversation, ticket and all. A factory
finds a dev on its own machine again when that happens.

### Where devs run

| The dev is | The factory reaches it | Needs |
| --- | --- | --- |
| On the factory's machine | Directly | Nothing |
| On another machine | Through your hub, sealed end to end, as the chef reaches sessions | `TAMALE_HUB_KEY` on both machines (see [Remote access](remote-access.md)) |

A dev connects to the hub as it starts when there's a key, and so does the factory, so
both are in your session list on your other devices. Dev sessions the factory can see that
aren't on the board yet are offered under **Devs**.

## The factory's agent

The factory's chat is an agent with the board's tools and none of the usual ones: it
doesn't edit files or run commands.

| Tool | What it does | Asks first? |
| --- | --- | --- |
| `list_tickets`, `read_ticket` | The board, and one ticket in full with its review | No |
| `write_ticket`, `delete_ticket` | Adds, changes, moves, assigns or removes a ticket | No |
| `list_devs` | The devs, what each is doing, and dev sessions that could join | No |
| `add_dev`, `remove_dev` | Takes a running dev onto the board, or off it | No |
| `start_dev` | Starts a dev in a repository on this machine | In `ask` and `accept-edits` modes |
| `start_ticket` | Sends a ticket to its dev | In `ask` and `accept-edits` modes |
| `send_verdict` | Passes your go or no go to a ticket's dev | In `ask` and `accept-edits` modes |
| `ask_dev` | A side question a dev answers without it joining its conversation | No |
| `read_dev` | A dev's transcript and what it's doing | No |
| `message_dev` | A prompt into a dev, which acts on it | In `ask` and `accept-edits` modes |

It's good at turning a loose description into tickets ("write tickets for adding rate
limits to the search API"), and at answering "what needs me?". It's told that starting
work and every verdict are yours: it does those when you ask, and never gives a go you
haven't.

> [!WARNING]
> In the default `auto` permission mode the factory's agent can start tickets and pass a
> verdict without asking, when you tell it to. A go makes a dev ship. Use `ask` mode
> (`shift+tab`, or `/permissions ask`) to approve each of those first, or do them from the
> board, where a go always asks once more.

## What's kept where

- The board is one file, `factory/board.json` beside your saved sessions. A machine has one
  factory, which is its only writer.
- Stopping the factory keeps the board, and devs keep working. What they did while it was
  stopped shows when it's back.
- A worker's branch is `tamale/<name>` and its worktree `.tamale/worktrees/<name>` in the
  dev's repository. The dev removes them when it ships. After a failed ticket they're left
  for you to look at.

## What it doesn't do yet

- A dev works in one repository. A ticket's repositories are for you and the dev to read;
  a ticket that spans several needs a dev in each, or splitting.
- The code view on the factory's review screen needs the dev on the same machine.
- The iPhone app and the hub's own page list the factory and devs as ordinary sessions.
  The board itself is in the session's page, which both open.
