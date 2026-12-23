# The factory

The tamale factory runs a board of tickets and the devs that work them. You write what you
want built as tickets, hand each to a **dev**, and decide one thing per ticket: **go** or
**no go**.

```sh
tamale factory
```

That starts the factory, or goes back to it if it's running. Inside any session, `/factory`
does the same. Its board is in the web UI: `/web` in the factory, or its row in the desktop
app or on your hub. In the desktop app, **Start factory** under the list (File → Open
Factory, ⇧⌘F) starts it and shows its board, or goes to it if it's running (the button
says **Open factory** then). `tamale web factory` does the same for a program: it starts
the factory in the background if it isn't running and prints its page's address.

A factory runs on the backend of whatever started it: the session `/factory` was typed in,
or the one on screen when the app's button was pressed (`tamale web factory <id>` names it
for a program), the login it's signed in with and a backend chosen in its picker included.
Started from a shell, it's the one your config and environment give. Its devs get the same
(see [Devs](#devs)).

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
2. **Pick it up.** Moving a ticket to In progress makes it *ready*. Give it to a dev on
   the board, or leave that to Start.
3. **Start it.** That sends the ticket to its dev. Nothing starts on its own. With no dev
   assigned, Start finds one (see [Who takes a ticket](#who-takes-a-ticket)), so a board
   with no devs at all can start its first ticket.
4. **The dev works.** It reads the ticket and the code, writes a spec, and hands it to a
   worker. When the worker is done the dev reads the diff, runs the checks the acceptance
   criteria call for, and sends defects back to a fresh worker without bothering you.
   Where the change is something you can see, the worker takes screenshots or a recording
   of it working.
5. **Review.** The dev puts the work up with a review: what changed, how it was verified,
   how it stands against each acceptance criterion, the risks, and what shipping will do,
   with the worker's screenshots and recordings in it. The ticket moves to Review and
   waits for you.
6. **Your verdict.**
   - **Go**: the dev carries out the ship plan, checks it worked, removes the ticket's
     worktrees and branches, and the ticket is done. The dev then clears its conversation
     (saved, as `/clear` does), so its next ticket starts from an empty one.
   - **No go**, with feedback: a fresh worker takes it on, building on the earlier one's
     branch unless your feedback calls for starting over, and it comes back for another
     round. The review always covers the whole change since the ticket began.
7. **Failed** means the dev couldn't do the ticket or couldn't ship it, and says why. It
   leaves things as they are, its conversation included, which says what went wrong. See
   [Picking a ticket back up](#picking-a-ticket-back-up) for setting it going again;
   another ticket starts from a clear conversation.

A dev moves its ticket from *working* on. Before that, and once it's done or failed, you
move it. **Take back** stops a dev and makes its ticket ready again: the dev is free for
another ticket (a different one starts from a clear conversation, the same one again
picks up where it was), and whatever is [queued](#a-devs-queue) for it waits until you
resume it.

### Picking a ticket back up

A ticket that failed, or that you took back, isn't started over: **Pick back up** goes on
from where it was left. (On one its dev is too busy for, that's **Queue again**.)

- **What you say goes with it.** The ticket's view has a box for what you've fixed or what
  to do differently, which is optional and comes before anything else the dev is told. What's
  wrong with the ticket itself you can change with **Edit** first.
- **What its dev is told**: the ticket as it's written now, how the last run ended and where
  (at work, or shipping), the branch and worktree it left, and the no goes it's had. So it
  can be another dev, or one that has had other tickets since. In another repository than the
  branch is in, it starts from the ticket.
- **It carries on rather than repeats.** Work that was finished and only failed to ship isn't
  done again: the dev sees how far shipping got, puts right what stopped it, and puts the
  ticket up for review again. A go it had before doesn't count; it waits for a new one
  (unless the ticket [ships without review](#shipping-without-review)).
- **The board carries on too**: the rounds count on, and the no goes stay with the ticket. The
  change under review is still all of it since the ticket began, without what has come into
  the branch from the one your repository is on since then.
- **From the dev's own session** works as well: tell it there to try again, and the ticket
  moves on the board as it works.

Moved to the backlog, queued for later or given to another dev, a ticket keeps what its last
run left until it's done.

### Shipping without review

A ticket can say it doesn't need your review: **Ship when done** in its form, in place of
**Needs your review**. Every ticket is reviewed unless you turn that off for it.

```
backlog → ready → working → shipping → done        (or: failed)
```

- The dev does the work and reads it as for any ticket, runs every check the acceptance
  criteria call for, and writes its review all the same. Then it ships by the ship plan
  right away: nothing waits for you, and no session list says it needs you.
- The review stays on the ticket, so you can read afterwards what was shipped and how it
  was checked. The card says **no review** (and **shipped unreviewed** once it's done).
- What the dev can't verify against every criterion, or can't ship, ends as **failed** with
  the reason, never shipped as it is.
- The dev itself is told, with the ticket, so this works while the factory is stopped. A
  dev running an older tamale that doesn't know the option puts the ticket up for review as
  it always did, and it waits for your go.
- **Take back** stops it as it does any ticket, while its dev has it. Whether a ticket is
  reviewed can be changed until it's started, like the rest of it; once a dev has it, take
  it back first.

The factory's agent and the ticket tools set this only when you ask for it of a ticket,
and a ticket drafted from a note never has it.

### Who takes a ticket

A ticket you've given to a dev goes to that dev. One with no dev goes, on Start, to the
first of these there is, looking at the ticket's repositories in order:

1. **The board's dev in that repository**, if it's free. A repository is written as a
   directory (`~/dev/api`) or as a folder's name (`api`). If that dev is on another
   ticket, Start says so rather than starting a second dev beside it: **Queue** lines the
   ticket up for that dev instead.
2. **A dev session already running there** that isn't on the board yet, and is idle. It's
   taken onto the board.
3. **A new dev**, started in the first repository that's a directory on this machine.

A ticket with no dev and no repository has nowhere to go: Start says what's missing.

A dev on the factory's machine whose session has stopped is started again when a ticket
is sent to it, and has **Start** beside it under Devs. With a ticket in hand it comes back
in the conversation that has it.

### A dev's queue

A dev takes one ticket at a time, and each dev has a **queue**: the tickets it takes
after the one it's on, in order. Line up an afternoon's work and the factory sends each
ticket as the dev gets to it; nobody has to press Start in between.

- **Queue** a ticket from its card or its view when its dev is busy, or drag a card onto
  a dev under **Devs**: onto the card to put it last, onto a row of its queue to put it
  before that one. A backlog ticket dropped there is made ready and given to that dev on
  the way. Queued on a dev that's free, a ticket starts at once.
- **Reorder** by dragging a row, or with the arrows on it; **×** takes a ticket out of the
  queue. It stays ready and stays that dev's, listed under **Not queued** on the dev's
  card, where **+** puts it back in line.
- **The next one starts by itself** once the dev has shipped its ticket and is free. A
  ticket up for your verdict holds the dev: the queue waits for your go (a no go sends the
  same ticket round again). A ticket that [ships without
  review](#shipping-without-review) doesn't wait, so a queue of those runs unattended.
- **A queue goes on hold** when a ticket of its dev's fails, or is taken back, since what
  comes after it may build on it. The card says why, and **Resume** starts the next one.
  The hold also ends by itself once the dev ships a ticket again: pick the failed one back
  up, give it its go, and the rest follows.
- **Pause** stops a queue from sending anything, without touching the ticket the dev is
  on; **Resume** sets it going. A pause only ends when you end it.

A queue only ever holds tickets that are ready and assigned to its dev: move one to the
backlog, start it yourself, give it to another dev or trash it, and it's out of the line.
The queue is kept with the board, so it's still there after the factory restarts.

## The board

The factory's page opens on the board, or on [the calendar](#the-calendar) if that's what
you last had there: **Board / Calendar**, in its header, goes between the two. The switch in
the top bar shows the chat instead, or the two side by side; `⌘B` flips between the board and
the chat. The iPhone app has a board of its own, with the same actions: see [The
factory](ios.md#the-factory) there.

- **Columns**: Backlog, In progress, Review, Done. Drag a card between Backlog, In progress
  and Done, or use the buttons on it. A ticket only reaches Review through a dev.
- **Repositories**: when the board's tickets are for more than one, each column has them
  together under the repository's name, in the same order in every column, with those that
  name none last. Click a name to fold that repository away on the whole board; the page
  remembers which are. A ticket goes under the first repository it names.
- **Cards** say where a ticket is, who has it, and the latest word on it. A ready card has
  the dev picker and **Start**; with no dev picked, the picker says where Start will find
  or start one, and **Start a new dev…** opens the devs with the ticket's repository
  ready to start one in. When its dev is on another ticket the button is **Queue**, and a
  queued card says where it stands in [the dev's queue](#a-devs-queue) (*Queued · next*,
  *Queued · 2nd*, *on hold*), with **×** to take it out. A working one shows what its dev
  is doing now.
- **Click a ticket** to read it, wherever it is: its title, where it is in its life (backlog
  to done, with the step it's at lit, or where it failed), its project, repositories,
  effort and dev, the latest word on it, and what it asks for, drawn as the markdown it's
  written in. The acceptance criteria read as a checklist, and the ship plan is set apart
  as what a go does (with none, what a go does by default). What can be done with it there
  is along the bottom: **Pick up**, **Start** or **Pick back up**, **Queue** and **Take
  out of queue**, **Take back**, **To backlog**, **Move to trash**, and **Edit** (or `e`)
  while no dev has it. A ready
  ticket's view has **Who gets it**: each dev with where it stands and what it's on, **Find
  one for me** (Start picks by repository), or **Start a new dev…**. `←` and `→` (or `k`
  and `j`) go to the tickets beside it in its column, and `esc` closes it. A ticket with a
  review opens on that: see [Reviewing](#reviewing).
- **+ Ticket** opens the form; **Edit** in a ticket that hasn't started opens it on that
  one. **Review**, at its foot, is whether the ticket waits for your go (see [Shipping
  without review](#shipping-without-review)). A new
  ticket's form starts with a box for a note: say what you want in a line or a paragraph
  and **Draft** (or Enter) fills the form in from it: title, project, repositories, effort,
  description, acceptance criteria and ship plan. It's written by a separate look-only run
  on the factory's backend, which reads the code in the ticket's repository when the form
  names one on this machine, so the description can point at real files. Nothing is on the
  board until you save: change what it wrote, or change the note and **Redraft**. What you'd
  already typed in a field the draft leaves out is kept.
- **The trash**, beside **+ Ticket**: **Move to trash** in a ticket's form, or a card
  dragged onto it, takes the ticket off the board. Open it to **Restore** one where it was,
  or **Delete** it for good; **Empty trash** deletes them all. A ticket goes for good 30
  days after it was put there. One a dev has has to be taken back first.
- The header names the factory's **machine**: a machine has one factory, and its board is
  for the work done there.
- **Devs**, along the bottom: a card for each dev, with how it stands (free, working, needs
  you, needs sign-in, can't be reached, stopped), the repository it works in and its model,
  the ticket it's on with what it's doing this moment, and **Up next**: [its
  queue](#a-devs-queue), numbered in the order it takes them, with **Pause** or
  **Resume** and why it's on hold when it is. Drag a ticket onto a card to queue it, and a
  row to reorder; under it, **Not queued** has the ready tickets that are the dev's but
  not in line. A dev that waits on you (an approval, a sign-in, work up for your verdict)
  stands out. Click a ticket on a card to open it. The heading folds the cards down to a
  line of names and back, each with how many it has queued, and still takes a dropped
  ticket; the page remembers which. **⋯** on a card, or **+ Dev**, opens the list, where
  you take on a dev that's running on this machine and isn't on the board (**Running, not
  on the board**), start one in a repository here (type the folder, or use the folder
  button beside it to look through this machine's and **Start the dev here**), or remove
  one from the board (its session keeps running).

### Reviewing

Click **Review** on a ticket in the Review column. It takes the whole page, and has
everything the verdict needs (so does any ticket that has a review, to read it again: one
that's done, or that shipped without waiting for a verdict):

- **The ticket**, over the review: where it is in its life and the latest word on it, and,
  folded under **The ticket**, its facts and what it asked for.
- **The review**, as the dev wrote it, with its artifact drawn as in any session:
  screenshots and recordings of the change included, when the worker could take them (see
  [Pictures and recordings](web.md#pictures-and-recordings)).
- **The pull request**, when the ship plan opens one: the review shows it before it
  exists, drawn as GitHub will draw it. See [Pull requests](#pull-requests).
- **The change**: the code view (pullspace) on what the dev's branch has committed since
  the ticket began, which is what a go ships. This needs the dev to run on the same machine
  as the factory; for a dev elsewhere, open the dev's own session to read the code.
- **Review / Both / Change**, the switch in its header, shows the review alone, the two side
  by side, or the change alone, as the top bar's switch does for a session's chat and code.
  Side by side, drag the line between them. The page remembers which you chose; a narrow
  screen has one at a time.
- **Say something to the dev**, under the review: it goes into the dev's own conversation,
  as if you'd typed it there, and the dev acts on it. Its reply shows under the review when
  its turn ends. So does what an artifact in the review sends (a button in it, **Revise**),
  and a line of the change you quote from the code view: all of it is said to the dev whose
  work it is, not in the factory's chat. The ticket stays up for review while you talk; the
  review is the one the dev submitted, until it submits another.
- **Go** asks once more before it ships. **No go…** takes your feedback first.

A laptop that's closed or goes to sleep in the middle of all this loses nothing: devs and
their workers go on once it's awake (see [Sleep](configuration.md#sleep)).

Earlier no goes stay listed with the review, so you can see what you asked for.

### Pull requests

A ticket whose ship plan opens a pull request ("push the branch and open a pull request
against `main`") has that pull request in its review, whole, before anything is pushed. A
ticket can be nothing but that: "open a pull request for what's on `fix/rate-limit`".

- The dev writes the title and the description as they'll be sent, and the review draws
  them as GitHub's page will: the title, **Open** or **Draft**, who merges how many commits
  into which branch from which, and the description as GitHub's markdown (tables, task
  lists, `> [!NOTE]` alerts, `<details>`, a new line kept as a line break, `@mentions` and
  `#123` as links, a template's comments left out).
- Above it the page points out what you'd want to catch: everyone the description
  **@mentions**, since GitHub notifies them, and any line that **credits a tool** (a
  "Generated with…" footer, a `Co-Authored-By` trailer). A dev is told to write neither:
  the pull request is yours, in your name.
- **No go** with what to change ("shorter title", "drop the table") and it comes back
  rewritten. **Go** pushes the branch and opens the pull request with exactly the title and
  description you read; the dev reads it back from GitHub to check, and the ticket's last
  word is its address.
- **Copy title**, **Copy description** and **Open GitHub's form** (the compare page with
  both filled in, once the branch is on GitHub) are under it, for opening it by hand.

It's drawn by tamale from GitHub's rules and colours, not fetched from GitHub, so it works
before anything is pushed and offline. What only GitHub knows isn't there: the pull
request's number, whether a login exists, a picture kept in the repository.

Any session's artifact can show one (the `PullRequest` component): ask "show me the pull
request for this branch before you open it".

## The calendar

The board shows what there is to do. The calendar, the other half of the switch in the
page's header, shows when: the same tickets on the days you plan them for, with your own
meetings beside them, since those decide which day a ticket fits. Plan a little for each
day, and on the day itself open the calendar, give each of today's tickets a dev and start
it.

A day is a plan and nothing more. **Nothing starts by itself** because its day has come, a
dev isn't told the day, and a ticket keeps its place on the board and in a queue whatever
day it's on.

- **Plan a ticket** by dragging it onto a day: from **Unplanned**, the list of tickets that
  aren't done and have no day, or from another day to move it. Drag it back to **Unplanned**
  to take its day off. Any ticket can be moved like this, whoever has it and wherever it is
  on the board.
- **Start from there.** The cards are the board's: a backlog one has **Pick up**, a ready one
  its dev picker and **Start** or **Queue**, and a click opens the ticket. The devs are along
  the bottom and the trash is in the header, to drop a ticket on as from the board.
- **A day** has its meetings, with the time they take in all, then its tickets: what waits on
  you first, what's done last. Two meetings at the same time are counted once in that time,
  and all-day ones aren't counted.
- **Left over**, on today, has the tickets whose day has passed and that aren't done, with the
  day each was for. They're marked on that day as well. Drag one onto today's own list, or
  any other day, to plan it again.
- **Week** and **Month** choose how much is shown. A month's day has as many tickets as fit
  and says how many more there are; click the day to go to its week. **Today** comes back to
  today. The page remembers which of the two you had, and always opens on today.
- On a narrow screen the week is a day at a time, and **Unplanned** is a line under it that
  unfolds.

Days are those of the factory's machine, wherever you look from.

### Your meetings

**Calendars**, over the days, is where you add the calendars your meetings are in: a name, and
the address of the calendar's ICS feed. Meetings are to look at. tamale only reads a
calendar, and changes nothing in it.

- **Google Calendar**: Settings → the calendar, under *Settings for my calendars* →
  *Integrate calendar* → **Secret address in iCal format**.
- **Outlook**, on the web: Settings → Calendar → *Shared calendars* → **Publish a calendar**,
  then copy its **ICS** link.

Each calendar has a colour. The factory asks for a feed again when it's been a quarter of an
hour and the calendar is on your screen, or at once on **Refresh**. When one can't be read,
**Calendars** has a mark, and says why inside; the meetings it had before stay. Google and
Outlook can take a while themselves to put a new meeting in a feed.

> [!WARNING]
> Such an address is a secret: anyone who has it can read the calendar. tamale keeps it on
> the factory's machine, in a file only you can read. It's never shown again, on the page or
> anywhere else, and neither it nor your meetings are given to the factory's agent. If one
> gets out, reset it where you got it, then remove the calendar here and add it again.

## Devs

A dev is a tamale session in a repository, and works in that repository: start one in each
that tickets are for.

```sh
cd ~/dev/api && tamale dev      # or /dev in a session there, or /dev ~/dev/api from anywhere
```

Or let the board start one (**Devs → Start one on this machine**, in a folder you type or
pick by browsing the machine's), or ask the factory to ("start a dev in ~/dev/api").

A dev works without a factory too. Type or paste a ticket into it, and it follows the same
loop with you in its own session:

- In the terminal, a line above the prompt says where the ticket is. `/go` ships what's
  up for review, and `/nogo <feedback>` sends it back.
- In its page, the verdict is a card above the prompt, its ticket is in the top bar, and
  the code view reads the worker's branch while the ticket is open.

A dev the factory starts (or `/dev` starts) uses the factory's backend, the login it's
signed in with included, even one chosen in its picker rather than set in your config;
and the factory has the backend of the session that started it. A
dev with no backend at all, one you started yourself on a machine without
`ANTHROPIC_API_KEY`, say, says **Needs a backend** on the board and in the session lists;
its page lists the backends to choose from, and a ticket sent to it meanwhile starts as
soon as one is chosen.

`tamale dev -c` starts a dev again on its last conversation, ticket and all. A factory
finds a dev on its own machine again when that happens.

If a dev's sign-in runs out in the middle of a ticket (a Claude Code login that expired,
say), the ticket isn't failed. Its card and the dev's row say **needs sign-in**; sign in
again on the dev's machine, from its page or with `/login` in its terminal, and the dev
notices and goes on from where it stopped (see [When a sign-in runs
out](backends.md#when-a-sign-in-runs-out)).

### Where devs run

A factory is its machine's. Its devs run there, and it reaches them directly: nothing to
set up. **Running, not on the board** lists this machine's dev sessions and no others; a
dev on another of your machines is for the factory there, and isn't offered here, whatever
your hub key reaches. Each machine's board is its own.

A dev connects to the hub as it starts when there's a key, and so does the factory, so
both are in your session list on your other devices.

A board that took on a dev on another machine before factories kept to their own still
has it, and reaches it through your hub, sealed end to end (`TAMALE_HUB_KEY` on both
machines; see [Remote access](remote-access.md)). Remove it under **Devs** to be rid of
it.

## The factory's agent

The factory's chat is an agent with the board's tools and none of the usual ones: it
doesn't edit files or run commands.

| Tool | What it does | Asks first? |
| --- | --- | --- |
| `list_tickets`, `read_ticket` | The board, and one ticket in full with its review | No |
| `write_ticket` | Adds, changes, moves or assigns a ticket; `skip_review` has it ship without review, which it sets only when you ask | No |
| `delete_ticket`, `restore_ticket` | Moves a ticket to the trash, or back on the board; only you delete one for good | No |
| `list_devs` | The devs, what each is doing, and dev sessions that could join | No |
| `add_dev`, `remove_dev` | Takes a running dev onto the board, or off it | No |
| `start_dev` | Starts a dev in a repository on this machine | In `ask` and `accept-edits` modes |
| `start_ticket` | Sends a ticket to its dev | In `ask` and `accept-edits` modes |
| `queue_ticket` | Lines a ticket up in [a dev's queue](#a-devs-queue), at the end or at a place in it, or takes it out. On a free dev it starts at once | In `ask` and `accept-edits` modes |
| `hold_queue` | Pauses a dev's queue, or resumes one that's paused or on hold | In `ask` and `accept-edits` modes |
| `send_verdict` | Passes your go or no go to a ticket's dev | In `ask` and `accept-edits` modes |
| `ask_dev` | A side question a dev answers without it joining its conversation | No |
| `read_dev` | A dev's transcript and what it's doing | No |
| `message_dev` | A prompt into a dev, which acts on it | In `ask` and `accept-edits` modes |

It's good at turning a loose description into tickets ("write tickets for adding rate
limits to the search API"), and at answering "what needs me?". It's told that starting
work and every verdict are yours: it does those when you ask, and never gives a go you
haven't. Whether a ticket ships without review is yours the same way: it never decides
that a change is small enough to skip yours.

> [!WARNING]
> In the default `auto` permission mode the factory's agent can start tickets and pass a
> verdict without asking, when you tell it to. A go makes a dev ship. Use `ask` mode
> (`shift+tab`, or `/permissions ask`) to approve each of those first, or do them from the
> board, where a go always asks once more.

## The chef

The [chef](chef.md) reads every factory's board on the machines that share your hub key, and
this machine's from disk when its factory isn't running: ask it what's waiting for review
anywhere, or where a ticket stands. It only reads. Its kitchen shows each factory's tickets
by status, and counts one with a review waiting as needing you.

## Tickets from anywhere

Any session on the machine works with its factory's board: `create_tickets` writes
tickets onto it (ask for a ticket, or to turn a larger directive into tickets, and it
writes them with what it knows from the conversation and the code), `read_tickets` lists
the board or reads one ticket in full, and `edit_ticket` changes one. `tamale tickets`
does the same from a script: `add`, `list`, `show`, `edit` and `rm`. See
[Tickets](tools.md#tickets).

## What's kept where

- The board is one file, `factory/board.json` beside your saved sessions, its trash in it. A
  machine has one factory, which is its only writer: tickets written from elsewhere are
  handed to it, or written while it isn't running, under its lock.
- The day a ticket is planned for is on the board with it. The addresses of your calendars
  are in a file of their own beside it, `factory/calendars.json`, that only you can read.
  Meetings are kept in memory only, and asked for again once the factory restarts.
- Stopping the factory keeps the board, and devs keep working. What they did while it was
  stopped shows when it's back.
- A worker's branch is `tamale/<name>` and its worktree `.tamale/worktrees/<name>` in the
  dev's repository. The dev removes them when it ships. After a failed ticket they're left
  for you to look at, and for the ticket to be picked back up from.

## What it doesn't do yet

- A dev works in one repository. A ticket's repositories are for you and the dev to read;
  a ticket that spans several needs a dev in each, or splitting.
- The code view on the factory's review screen needs the dev on the same machine.
- The iPhone app's board has no code view and no repository picker: read a change, or
  browse for a ticket's repository, on the factory's page. It doesn't show or change a
  dev's queue either: a queued ticket is a ready one there, and Start on it says its dev
  is busy.
- The terminal's board panel shows each dev's queue; queueing and reordering are done on
  the page or by asking the factory.
- The calendar is on the factory's page only: the iPhone app and the terminal's board panel
  don't show it, or the day a ticket is planned for.
- A ticket doesn't start on its day: you start it. It has a day and no time of day.
- Calendars are only read: a ticket isn't put in yours.
