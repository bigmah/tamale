# Browser and web UI

## Browser

`/browser` lets you use the session from a browser tab as well. Everything works there
as it does in the terminal, because the browser shows the same screen: tamale serves a
page running its browser client, written in Rust and compiled to WebAssembly, and sends
it the cells each frame changes. tamale prints the address and opens it in your default
browser.

The tab and the terminal take turns. Opening the tab moves the session to it, and the
terminal shows a notice; pressing a key in the terminal moves the session back, and a key
or click in the tab moves it there again. One tab is connected at a time: opening the
address in another tab disconnects the first. `/browser` again shows the address, and
`/browser off` stops serving (closing tamale does too).

- Cmd shortcuts stay with the browser (Cmd+V pastes into the prompt); other keys go to
  tamale. Browsers keep a few Ctrl shortcuts, like Ctrl+W, for themselves. The mouse
  wheel scrolls and clicks work as in the terminal; dragging selects text and copies it.
- `/login` still signs in through the terminal tamale runs in.
- `/copy` and `/paste` use the clipboard of the machine tamale runs on.

The server only listens on 127.0.0.1, and each address has a random token. Requests
without it are refused, as are pages from other sites (checked with the `Origin` and
`Host` headers), so only you can drive the session. Treat the address like a password:
anyone with it and access to your machine can run the agent.

**How it works.** The client (`browser/client`) draws with [Ratzilla](https://github.com/ratatui/ratzilla)'s
WebGL2 backend. tamale draws the browser's screen with an ordinary ratatui `Terminal`
whose backend records the changed cells instead of writing escape codes, and sends them
over a WebSocket; the client keeps a copy of the screen and redraws it, and sends back its
size and input (keys, text from input methods, pastes, wheel and clicks). Both directions
use the types in `browser/protocol`, encoded with postcard.

**Changing the client.** `cargo build` builds it (see *Building the browser apps* in
[Development](development.md#building-the-browser-apps)), so change `browser/client` or
`browser/protocol` and rebuild tamale. `cargo test --workspace` also runs the protocol's tests.

## Web UI

To reach a session from a phone or another computer, see [Remote access](remote-access.md).

`/web` moves the session into a browser tab, as a web page rather than a copy of the
terminal. From then on the terminal shows only the address, whether the agent is working,
how many tabs are open and the cost. There, `o` opens the page again, `c` copies its
address, `Esc` (or `/web off` in the page) ends the web session and brings the conversation
back to the terminal, and `Ctrl+C` quits. Any number of tabs can be open.

- **Chat.** Replies are rendered as markdown, with highlighted code blocks and copy
  buttons. Tool calls appear as compact steps that open to show their output; long runs
  fold. Type `/` for a menu of commands. Once a command that takes one of a few things is
  typed, the menu lists them: the levels after `/effort `, the modes after
  `/permissions `, `pause`, `resume` and `clear` after `/goal `, the directories you've
  added after `/rm-dir `. `↑`/`↓` move, `Enter` takes one and sends it, `Tab` only writes
  it; anything else you type goes as you typed it. `/add-dir` alone opens a folder picker
  (see [Additional directories](configuration.md#additional-directories)). `/factory`,
  `/dev` and `/chef` lead to another session: the desktop app goes there, as a terminal
  does, and a page in a browser says which session it is.
  A long conversation opens with its last hundred or so entries; the ones before come a
  page at a time as you scroll back toward them (or press **Show earlier messages**), and
  what's on screen stays where it is while they do. So a session with thousands of entries
  opens as fast as a new one. `Enter` sends (or queues while the agent works),
  `Shift+Enter` adds a new line, `↑`/`↓` recall earlier prompts and `Esc` interrupts.
  Approvals appear above the prompt: answer with the buttons or `y`, `a` and `n`.
  The agent's questions do too, as a card: click options (or press `1`–`9`), type your own
  answer if none fit, and press **Next** / **Send answers** or `⏎`; `←`/`→` switch questions.
  So does a card for a sign-in that ran out, which signs you in again and then asks what
  it stopped (see [Backends](backends.md#when-a-sign-in-runs-out)).
  The top bar shows the permission mode (click to cycle), the model and the effort it's
  run at, context use and cost. The model opens the model picker, and the effort beside
  it a list of the levels, each with what it does and the one in use ticked: click one, or
  `↑`/`↓` and `Enter`, or its number; `Esc` closes it. Where the backend takes only some
  levels for the model (a provider that has no `xhigh`, a model that takes none), the
  list has only those, and says why.
- **Remote.** The globe in the top bar says whether the session is on your
  [hub](remote-access.md), and puts it there: lit while it's on, amber while it connects.
  Off, with a hub key set where tamale runs, a click connects it, as `/remote` does (in a
  page, `/remote` leaves the terminal on the conversation rather than showing its QR
  code). On, it opens a small box with **Copy link** (the hub's link to this session, for
  a phone or another machine whose browser holds your key), **Open in browser** and
  **Turn off** (`/remote off`). With no key it says what remote is and takes one pasted
  from the hub's site, for this session (`/remote <key>`); a key is never shown back. A
  session you're looking at through the hub shows it on, with the link to copy and
  nothing to turn off, since that would take the page away; a chef, a factory and a dev
  are reached through the hub, so theirs has no **Turn off** either. Under 540px of width
  the button gives way, and `/remote` is typed.
- **Code.** The switch in the top bar puts the chat, the code or both on screen; the
  telescope on it is the code, with a count of the files that have uncommitted changes.
  `⌘B` or `/review` (or `/code`, `/diff`) shows and hides the code, and the page comes back
  to the two side by side after a reload. Drag the line between them to resize them
  (double-click resets it). A window too narrow for both shows one at a time.
  The code is [pullspace](https://github.com/bigmah/pullspace), an IDE-style code browser
  and reviewer, on your uncommitted changes: the working tree (staged, unstaged and
  untracked files) against `HEAD`. It opens on **Changes**, the files that differ, with the
  first of them as a diff; **Files** is the whole repository. It has search across the
  repository, go to definition and find references, and reads the files again after each
  tool result. It runs in the page as WebAssembly and never talks to GitHub; tamale hands
  it the files over the page's socket.
  - *From the chat to the code.* Steps that read or changed a file have an **open** or
    **diff** link, and file paths in replies (`src/web.rs`, `src/web.rs:120`) are links:
    each opens that file there, at that line. `/review <path>` does too.
  - *From the code to the chat.* **Ask** (`⌘⏎`) quotes what you're looking at into the
    prompt: the code you selected, or the line whose number you clicked, or just the file.
  - *Commits and branches.* The bar over the code picks what's read. **Working tree** is
    the above. **Commits** reads one commit at a time, against the one before it: pick the
    branch, then a commit from its list (the arrows step to the one after and the one
    before). **Branches** reads what one branch has that another hasn't, from where the two
    parted, as a pull request between them would show it: the branch you're on against the
    repository's main one to start with, either side changeable, and a button swaps them.
    All of it is read from the repository on the session's machine, so it's there for
    commits and branches that were never pushed.
  - *On a phone.* The files are behind the button at the left of pullspace's bar, diffs
    are one column, and the search box takes the bar while you type in it.
  - While you're on the code alone and the agent asks for an approval or an answer, the
    chat comes back.

  It works through a hub too: pullspace is part of the page's module, which comes through
  the tunnel (gzipped, cached by the browser), and the repository's files come over the
  session's socket, end-to-end encrypted like everything else on it.
- <a id="artifacts"></a>**Artifacts.** Every reply read in a page is an artifact and nothing else, however short: a yes
  or a one-line command is a small card, and a longer answer has whatever it needs
  (diagrams, steps, tabs, diffs, charts, filters, follow-up questions). That goes for
  whatever was asked from a page (this one, the desktop app, the hub's, the iOS app), in any
  session; what's typed in a terminal is answered there, as markdown, since a terminal can't
  draw one. What the agent says between tool calls, while it's still working, is a line of
  text. The model writes it in [OpenUI Lang](https://www.openui.com/docs/openui-lang)
  as a fenced ```` ```openui ```` block: one `name = Component(args…)` statement a line,
  using tamale's component library (the `openui/` crate). The page draws it with its own
  Dioxus components (`openui/dioxus`), as part of the page rather than in a frame,
  so an artifact is data and never runs script. It's drawn while it streams in, `root`
  first, and its controls can keep `$state`, filter lists or send the agent a message.
  - *What it's made of.* Paths through code are diagrams: a `Flow` for one straight path,
    a `Diagram` for what branches, merges or loops (laid out from its edges, top to
    bottom), a `Sequence` for who sends what to whom. Code and diffs are coloured by
    language, lose the indentation their lines share, and can mark the lines to look at;
    a diff is numbered from its hunk headers. Charts write their values on their marks
    where there's room, and a series can take a colour that means something. `Steps` can
    be walked one at a time.
  - *Files are links.* A file's name in an artifact (in backticks, in a table's code
    column, at the head of a code block or a diff) opens that file in the code view, at
    its line when it gives one.
  - *It fits its own width.* An artifact lays itself out for the room it has, not the
    window's, so it's as compact in a narrow chat beside the code as it is on a phone:
    flows become timelines, wide tables a card a row, and code wraps under its own
    indentation rather than scrolling.
  - *Calls that are nearly right are drawn as meant* (a callout's variant given last, a
    tab given an id it doesn't take), and what really can't be drawn is listed under the
    artifact once it has finished.
  - <a id="pull-requests"></a>*Pull requests.* A `PullRequest` is one before it's opened:
    its title, branches and description drawn as GitHub's page draws them (GitHub's
    markdown, colours and sizes), with who it would notify and any line crediting a tool
    pointed out above it, and buttons to copy the title or the description or to open
    GitHub's own form filled in. Ask for one ("show me the pull request before you open
    it"), put the text right, then have it opened. A dev's review has one whenever its
    ticket ships as a pull request: see [Pull requests](factory.md#pull-requests).
  - *Markdown is drawn.* A code block of markdown shows what it makes, the way GitHub draws
    it, with **Source** beside it for the text as it's written. Tables, task lists and the
    rest are drawn in an artifact's prose too.
  - <a id="pictures-and-recordings"></a>*Pictures and recordings.* `Image` and `Video`
    show a file on the session's machine by its absolute path (a `.png`, `.jpg`, `.webp`
    or `.gif`; an `.mp4`, `.mov` or `.webm`), in the project or the temporary directory
    and at most 32 MB, or a picture at an `https` address. The page asks tamale for the
    file over its socket, as it does for a video in the chat, so they show through a hub
    too. The guide asks for them wherever a change can be seen: a screenshot of the page
    after a UI change (before and after, side by side, when that's the point), a
    recording of a flow working, taken this session with whatever the project already
    drives its UI with and kept in a scratch directory from `mktemp -d`, not in the
    project. A [dev's review](factory.md#reviewing) leads with them. An artifact opened
    in a tab of its own has no session to ask, and names the file instead.

  The bar above it can **revise** it (puts `Revise the "<title>" artifact: ` in the
  prompt; the model answers with the whole updated document), download its document,
  expand it (`Esc` closes) or open it in a new tab. Back in the terminal, each artifact
  is [drawn there too](commands.md#artifacts-in-the-terminal). The sparkle button beside Send asks for one in a
  tap ("Can you generate an artifact for this?"), as in the iOS app; it hides while you
  type. Where a session's instructions don't carry the artifact guide (its last prompt came
  from a terminal), asking for one gets one through the [`artifact` tool](tools.md), which
  hands it the guide and shows what it then writes.
- **Artifact guide.** How to write artifacts lives in a guide (`src/web/artifact.md`: the
  output contract, OpenUI Lang's syntax, how to design one so its first screen is the
  answer, which diagram and which components fit which kind of answer, how to quote code
  and diffs, and a quality checklist). The component reference in it is generated from the library, so it
  always matches what the page can draw. While replies are read in a page it is added to the
  system prompt, and each prompt only carries a short reminder. To use your own, put it in
  `~/.config/tamale/artifacts.md`; it replaces the built-in prose, and the reference goes
  where it says `{{components}}` (or at the end).
- **Saving and resuming.** Every finished artifact is also saved as an `.openui`
  file in `~/.local/share/tamale/sessions/<session-id>/artifacts/`, named after its title
  plus a short content hash, so revisions sit side by side. Artifacts are part of the
  conversation, so `tamale --continue` (or `--resume`) followed by `/web` shows them all
  again, ready to revise.
- **Artifacts gallery.** `/artifacts` in the page (or its button in the top bar) opens
  every saved artifact of this project: this session's first, then
  earlier sessions' by their last activity. Pick one on the left (or filter and use
  `↑`/`↓`; `Enter` opens it in a tab; drag the line between the two to resize the list)
  to see it on the right, where it can be shown in
  the chat, revised, downloaded or opened in a tab. Revising one from an earlier session
  points the model at its saved file. In the terminal, `/artifacts` opens the
  conversation's own, and `/artifacts files` lists this session's files.
- **Model picker.** `/model` in the page (or the model in the top bar) lists the models
  the session's backend offers, the same list as the terminal's picker (a provider's
  `/models` endpoint, so all of OpenRouter's for OpenRouter), with the one in use ticked.
  Type to filter by id or name, `↑`/`↓` and `Enter` (or tap) to switch; an id that isn't
  listed can still be typed and used. `/model <id>` switches directly. It opens on the
  list the backend gave the last time, while that's asked for again.
  The effort levels are a row over the list, so both are set in one place.
- **Backend picker.** `/backend` in the page (or a click on **via …** under the prompt)
  lists the backends the session's machine has: each Claude Code, Codex and Antigravity
  login, the Anthropic API, the providers with a key, and a row to sign in to another
  Claude Code account. What's known is listed at once, and the rest as each CLI answers,
  which takes Antigravity's a few seconds. Click one to switch; the conversation carries over. A login that
  isn't signed in signs in when chosen, through the sign-in card (Claude Code's from the
  page; the others' take a terminal). A session with **no backend** (no `ANTHROPIC_API_KEY`
  where it runs, and none configured) shows the list in a card above the prompt, and what
  was asked meanwhile, a factory's ticket included, goes out once one is chosen.
- **Talking to the session with Gemini.** As in the [iOS app](ios.md), Gemini can drive
  the session for you by voice. The waveform button in the top bar (or `/voice`) opens a
  card above the prompt and starts a conversation through Gemini's Live API: ask "is there
  a compilation error?" and it sends tamale a prompt, says so, and tells you how it went
  when the turn ends. It can read the conversation, check the status, look at the
  uncommitted changes, interrupt, and answer tamale's questions. When tamale asks
  permission, Gemini reads the request out and answers only after you say yes or no; it
  never picks "always". You can also type to it, mute the microphone, or fold the card
  (tap its header) to give the chat the room. The approval and question cards stay on
  screen, so a tap still answers when that's quicker. The waveform on an artifact's bar
  starts the same conversation about that artifact: Gemini gets the page's text (and its
  HTML when that isn't long), and can still have tamale revise it.
  - *The key.* The page uses `GEMINI_API_KEY` from tamale's environment, or a key pasted
    into the card's settings (the gear), which tamale keeps in
    `~/.config/tamale/gemini.json`, readable only by you, and which wins over the
    environment's. Get one at [AI Studio](https://aistudio.google.com/apikey). The settings
    also pick a model (by default the newest Gemini Live model your key can use) and a
    voice. The key, your voice and what Gemini reads of the session go only to Google,
    straight from the browser.
  - *The microphone.* Browsers only give it to secure pages: through a hub (https) or at
    this machine's own address (`127.0.0.1`), not at a network address (`/web lan`), where
    you type to Gemini instead.
- **Lessons.** `/learn <what>` ("/learn how this branch changes retries"), or the mortarboard
  button beside the film button (`/learn` alone: whatever you were just discussing), asks
  for a lesson instead of an explanation: an artifact (`root = Lesson(goal, parts)`, see
  `openui/src/lesson.rs`) that builds the subject from the ground up. It starts with the
  simplest case on a concrete example, written for a curious 9th grader, and each part adds
  one piece of complexity until the last part is the goal. For a branch or PR, it builds up to
  `main` first and then explains the change in terms of the parts before it. The page shows
  one part at a time, with a rail of every part and what you've marked understood. Each part
  ends with checks: open questions (`Check`, with a hint, and what a good answer covers once
  you've answered) and multiple choice (`QuickCheck`, answered on the spot; with several
  right answers you tick them and check). A part can be an experiment, too: a control
  that switches what a table or a diagram shows, or steps walked one at a time. It also
  has a discussion. Answers, questions and replies go to the agent as ordinary messages whose
  first line names the lesson and part (`[Lesson: <title> · Part 2: <part>]`). The agent
  tutors Socratically: a verdict (**Right.**, **Partly.** or **Not yet.**), the missing
  piece shown on the simplest case, and one follow-up question. The page finds those
  exchanges in the conversation by that line and shows them in the part they came from, so
  a lesson open full screen stays open while you work through it. The how-to is the artifact
  guide's Lessons section, so every backend knows it.
- **Animated videos with Manim.** `/video <what>` ("/video how a hash map handles
  collisions"), or just asking for an animation in your own words, has tamale write a
  [Manim](https://www.manim.community/) scene, renders it in a scratch directory from
  `mktemp -d` (not in your project), fixes it if rendering fails, and ends its reply with the
  video, which plays in the chat (with a download button). The how-to is part of the artifact
  guide, so every backend knows it. The film button beside the artifact button (or `/video`
  alone) asks for a video of whatever you were just discussing; like that button, it hides
  while you type. Manim must be installed on tamale's machine
  (`uv tool install manim`, plus ffmpeg, and LaTeX for equations; [TinyTeX](https://yihui.org/tinytex/) needs no admin rights); if it isn't, tamale says so
  rather than install it. Any reply can show a video this way: a fenced block whose info
  string is `video`, holding the file's path. The page asks tamale for the file over its
  socket, so it plays through a hub too; it must be an `.mp4`, `.mov`, `.webm` or `.gif` of at
  most 32 MB in the project or the temporary directory.
  - *Narration.* With a Gemini key (the same one the page's voice uses: one saved in the
    page, else `GEMINI_API_KEY`), videos have sound. The guide gives the backend a small
    Python helper to paste into the scene: each step is wrapped in
    `with narrate(self, "…"):`, which has Gemini speak the line, adds it with Manim's
    `add_sound` and stretches the step to fit, so the speech lines up with what's on
    screen. The key stays out of the prompt: tamale hands it (and the chosen voice) to the
    agent's commands as `TAMALE_GEMINI_KEY` and `TAMALE_GEMINI_VOICE`. Ask for a silent
    video to skip it; if the speech fails, the video renders silently at the same pace.
- Commands that open a picker in the terminal (`/resume`, `/rewind`) explain their
  argument forms instead; `/effort`'s levels are in the command menu and under the effort
  in the top bar. `/login` still runs
  in the terminal.

The address works the same way as `/browser`'s: the server listens only on 127.0.0.1
with a random token, and checks the `Host` and `Origin` headers. The page also sends a
strict Content Security Policy, and model output is never treated as HTML in the page
itself; the only site besides tamale it may reach is Gemini's API
(`generativelanguage.googleapis.com`), for the voice conversation. Artifacts are drawn by
the page's own components from an OpenUI Lang document, so nothing a model writes runs as
script; their links open only http(s) and mailto URLs, and their images only https ones.
Each finished artifact is also served from its own unguessable `/artifact/<id>` URL: the
same app, drawing that one document (carried as JSON data in the page) on its own.

**How it works.** `src/web.rs` sends JSON over a WebSocket. Assistant markdown is turned
into HTML in tamale (`src/web/render.rs`, which uses pulldown-cmark), and code is
highlighted with syntect into token classes that the stylesheet colours. Each sync sends
only the entries that changed since the last one, at most every 40 ms. A page asks for the
end of the conversation as it connects (`tail=<entries>` beside its token, or in the
handshake through a hub) and gets that much, at most 512 KB; `{"t":"older","before":n}`
gets the page before entry `n`, as the iPhone app asks. Without `tail` a client gets all
of it, as before. Reads of the
workspace's files and changes are answered by the server task itself (`src/web/pullspace.rs`
and `src/web/diff.rs`).

**The page** is a [Dioxus](https://dioxuslabs.com) app written in Rust (`web/`, a crate of
its own outside tamale's workspace) and compiled to WebAssembly: `src/web/index.html` loads
`/app.js`, which loads the module, `/app_bg.wasm`; `src/web/app.css` styles it. It holds the
session as signals (`web/src/app.rs`) that the components (`web/src/ui/`) draw, keeps the
connection (`web/src/conn.rs`), seals it end to end on a session reached through a hub
(`tamale_core::e2e`, the same code tamale answers with, on the `snow` crate), reads the
session's messages as the types tamale writes them with (`tamale_core::wire`), and
reaches the browser through web-sys (`web/src/host/web.rs`) rather than script. The CSP adds
`wasm-unsafe-eval`, and for pullspace (below) `unsafe-eval` and inline styles; inline script
stays shut. Replies keep coming as HTML rendered by tamale; the page splits
them into their top-level blocks, so streaming redraws only the last one and artifacts above
it don't reload. `cargo build` builds it into tamale (the module gzipped, about 2.3 MB with
pullspace in it; see *Building the browser apps* in
[Development](development.md#building-the-browser-apps)), so after changing `web/`, rebuild
tamale. `cd web && cargo test` runs its own tests. A hub passes `/app_bg.wasm` through; a hub from before the page was WebAssembly
doesn't, and needs updating.

**The desktop app** is the same app, built for this machine instead of for the browser.
`tamale --local` opens it (`tamale --local <address>` on a session `/web` printed). From
tamale's repository that's `cargo run --release -- --local`, which builds the app first:
a few minutes the first time, a moment after that. A tamale installed without its source
runs the `tamale-web` beside it, on the search path, or the app among your applications.
On a Mac that's Tamale.app, an app to keep, with tamale inside it:

```sh
curl -fsSL https://raw.githubusercontent.com/bigmah/tamale/main/install-app.sh | sh
```

puts the latest release's in `/Applications`, and that line again or `tamale update` brings
it up to date. It's signed by tamale's developer and notarized, so macOS opens it without a
question and goes on allowing an update what it allowed the one before.
`sh web/macos/package.sh --install` builds the same app from the source, into
`~/Applications`. Built by hand it's `cd web && cargo run --release`, or
`web/bundle-desktop.sh` for `TamaleWeb.app` (it needs only cargo), which is what
`--local` runs. Nothing of the page is rewritten for it. The components, the session's state
and the connection are the code above, compiled natively and drawn in the system's webview
by Dioxus' desktop renderer, so what you see is what the browser shows. What differs is
the one module the app reaches its surroundings through, `web/src/host/`: `web.rs` is the
browser, through web-sys; `native.rs` is this machine. There the sockets, the clock, the
clipboard and downloads are the process's own (downloads go to `~/Downloads`), what a page
keeps in its storage is kept in `~/.local/share/tamale/app.json`, a video's bytes are
served to the window by the app, and links and an artifact's own page open in your
browser. The document is in the webview, outside the app, so a small script in the window
(`web/src/host/bridge.js`) keeps the app told of what a page would read there (the
window's size and focus, where the panes are, how far the chat is from its end, the
prompt's selection) and hands it the keys it answers anywhere while they can still be
stopped. pullspace is compiled in the same way, from the same crate.

<a id="the-session-list"></a>Around the session is what a [hub's page](remote-access.md)
puts around one: **the list of sessions**, in a pane on the left, beside the one showing.
It's in parts, the same on the hub's page and in the app: a **chef** first, then one part
for each **machine**. A machine is where the work of one place gets done, with a
[factory](factory.md) of its own, so everything that runs there is under its name:

| Part | What's in it |
| --- | --- |
| *(no heading)* | A **chef**, which looks after the others: first, in amber. |
| **A machine's name** | That machine's sessions: its [pull requests](prs.md) first, in violet; its [factory](factory.md), in teal; then its **devs**, each called by the ticket it has (its folder when it has none) and tagged `DEV`; then its other sessions, a [worker](tools.md#workers) among them, tagged `WORKER`. This machine's comes first in the app, marked *this machine*, then each of your other machines', by name. |

A machine's heading says whether it's connected (a green square; hollow, and *offline*,
when none of its sessions is), how many of its sessions wait for you (an amber count), and
what runs there: `pull requests · factory · 2 devs · 3 sessions`. Since every row is under its machine's
name, a row's line doesn't say the machine again.

A [worker](tools.md#workers) is listed under the session that started it, indented, for as
long as it works: a dev's under the dev. Click it to watch what it's doing; when it's done
it leaves the list, and the app goes back to the session that started it, which has its
summary.

<a id="machines"></a>**In the app each machine is a card**, and the pane is as wide as that
takes (drag its edge for more). This machine's is first, marked *this machine*, with one
for each other machine a [hub](remote-access.md) lists for your key (one that runs
something, or that's only [standing by](remote-access.md#the-standby) to be asked), and one
for each Mac whose screen you've added and whose tamale isn't on the hub. A card's head has
what can be done *there*:

| On a card | Does |
| --- | --- |
| ⌄ | Folds the card to its head, and back. Which are folded is kept. |
| A small screen | That machine's screen, if it's a Mac you've [added](#remote-macs): its picture on the card, live, and away again. A click on the picture opens it up beside the list to work on. Its dot is green while connected. |
| **+** | A new session on that machine (⌘N for this one). Dim on a machine whose tamale isn't on your hub to ask; it says what that takes. |
| The board | That machine's [factory](factory.md): starts it, or goes to it (teal while it runs). ⇧⌘F for this one. Dim where **+** is. |
| The pull request | On this machine's card: your [pull requests](prs.md) (violet while it runs). ⇧⌘P. For another machine's, **Its pull requests** under ⋯. |
| A lock | On this machine's card: [isolates it](remote-access.md#an-isolated-machine) from your others. |
| ⋯ | **Rename…**, what's to do with its screen (**Add its screen…** on one that has none yet, else open, connect, disconnect, forget), **Clear offline** for one with sessions that are gone, and on this machine **Share this Mac's screen…**. |

A machine goes by the name its system gives it: a Mac's name on its network
(`Tonys-Mac-mini.local`, from System Settings → General → Sharing), any other machine's host
name. **Rename…** gives it a name of your own in its place (*Build box*); the card then says the system's name in small
beside what runs there. It's this app's name for it, kept with what else the app remembers,
and its Mac's tile goes by it too. Nothing typed gives it its own name back. To have a
machine go by another name everywhere (the hub's page, a terminal's `/sessions`, the iPhone
app), set `TAMALE_HOST_NAME` where its tamale runs.

Each row has what the session was first asked (or its folder), a line under it, and a dot
for what it's doing: grey for idle with how long, violet while it works, amber when it
waits for you, hollow when its tamale is offline. The line says where it stands, then
where it is:

| The line | Means |
| --- | --- |
| `Needs approval` | A tool call waits to be allowed. |
| `Your verdict · T-3` | A dev's work on that ticket is up for review: go or no go. |
| `T-3 · working`, `T-3 · shipping`, `T-3 · failed` | Where a dev is with its ticket. |
| `Free`, `Free · shipped T-3` | A dev with nothing in hand. |
| `1 for your verdict · 2 working · 1 failed` | The factory's board. `2 to start` or `Nothing to do` when nothing is under way. |
| `2 need you · 1 new` | Your pull requests. `12 open` or `Nothing open` when none do, `Can't reach GitHub` when it can't be read. |
| `Needs sign-in` | Its backend's login ran out (see [Backends](backends.md#when-a-sign-in-runs-out)). |
| `Needs a backend` | It has none yet: choose one on its page. |
| `Working · dev/api` | It's in the middle of a turn. |
| `dev/api · model` | Idle, in that folder, with what it runs. |

A dev's or the factory's line ends with its machine's name when the list has more than
one machine, since those rows aren't under it. A browser tab on the hub's page counts the
rows that wait for you in its title.

In the app, the sessions running in the background on this machine come from
`tamale ls --json`. Click one to go to it, which asks it to serve the web UI's socket (`tamale web <id>`, below);
`Alt+↑`/`Alt+↓` moves between them and `Alt+1`–`9` jumps. One session is on screen at a
time, and leaving it ends everything the window was doing for it. What it showed is kept
while the app runs (the end of the conversation, and the artifacts it had fetched), so
going back to a session draws it at once, before it has even connected; what happened
meanwhile joins it when it has. The app starts on the one
it showed last if that's still running, else on the one here that did something last. One on
another machine is opened while the hub is still being asked whether it's there. The pointer
resting on a session of another machine's connects to it, so that it's there by the click; a
connection nothing comes of is closed after twenty seconds, and the session shows it nothing. ✕ on
a row's hover closes that session, after asking. Drag the line beside the list to resize it,
or all the way left to put it away; a click on the line (or ⌘O) brings it back, and a
double-click resets it.

**Sessions on your other machines** are in the list too, once `TAMALE_HUB_KEY` is set: the
ones a [hub](remote-access.md) lists for that key, as its page and `/sessions` in a terminal
show them. They follow this machine's, under each machine's name, with what each runs (its
model) beside its folder, a hollow dot for one whose tamale
is offline, and **not encrypted** on one that isn't. A session of this machine's that is on
the hub as well is listed once and reached directly. Click one on another machine and its
page opens here through the hub, end-to-end encrypted with the key, exactly as the hub's
page shows it; ✕ closes it on its machine, after asking, and on an offline one takes it
off the hub's list (**Clear offline**, under the list, takes them all). The app asks the
hub as tamale's terminal does, with the key's bearer value and never a cookie, and like the
terminal it doesn't take the hub's word for a session that isn't encrypted (`[hub] e2e =
false` there): that one opens in your browser, on the hub's page. The key comes from the
environment (opened from the Finder, your login shell's), and the hub is `TAMALE_HUB_URL`,
else `[hub] url` in `~/.config/tamale/config.toml`, else tamale-hub.com. If the hub can't
be asked (a key it doesn't know, no network), the list says why under this machine's
sessions, which work as before; without a key nothing changes.

**+** on this machine's card (⌘N) asks where a new session goes: type a folder (anything
that starts with `~` or `/`), pick one with the system's dialog, or take one a session
already runs in, and `tamale web new` runs there. **Remote**, over the folders, starts it
connected to your hub (`tamale web new --remote`), so your other machines and your phone
have it from the start rather than once `/remote` is run in it; the app remembers how you
left the switch, and it takes a hub key. An address `/web` printed, typed there or given as
an argument, opens that session in the app instead; a hub's own address opens in your
browser, for its keys and whatever other keys that browser holds. The board on the card
(File → Open Factory, ⇧⌘F) starts this machine's [factory](factory.md) with
`tamale web factory` and shows its board; with the factory running already it goes to it.
Started with one of this machine's sessions on screen, the factory runs on that session's
backend.

<a id="starting-on-another-machine"></a>**On another machine's card** the same two start
things *there*. **+** asks for a folder on that machine: typed, one its sessions already
run in, or **In a folder you choose…**, which looks through that machine's folders as the
system's dialog does this one's (up a level, into a folder, a filter, `.` for hidden ones,
`git` beside a repository) and has **Start a session here**. The folders are listed by a
tamale on that machine, over the same sealed channel, so the hub doesn't see them. The
session is started there, on your hub, and opened here. The board starts that machine's factory, or
goes to it. The app asks through the hub, over a sealed channel to that machine, so the hub
sees only that something was said; the tamale there checks the folder exists and starts it
as it would its own. What it asks is a session that machine has on the hub (its factory or
one of yours, whose backend what's started then has), or else the machine's
[standby](remote-access.md#the-standby), which starts things on the backend the machine is
set up with.

**The app keeps this machine's standby running**, so that any machine with the app open can
be started on from the others, whatever else runs there: with a hub key set, it starts the
standby when it opens (`tamale web standby`, which also replaces one that an older tamale
started) and looks every couple of seconds, with the list, that it's still there. It's a background tamale with nothing to show: no window, no
row in any list, nothing counted on a card. A machine with only its standby is a card that
says nothing runs there, with **+** and the board ready; with a Mac's screen added as well,
the one card has both. An [isolated](remote-access.md#an-isolated-machine) machine keeps its
standby, since isolation is about what it reaches, not what reaches it. Quitting the app
leaves the standby running, like the sessions; `tamale standby off` stops it, and
`TAMALE_STANDBY=off` in the app's environment (your login shell's, opened from the Finder)
keeps the app from starting it. A standby that won't start (a tamale older than the app, a
key the hub has dropped) is tried again after a while, not with every look. On a machine
without the app, `tamale standby` does the same by hand.

With neither a session nor a standby there, the two buttons are dim and say what's missing:
the app open on that machine with the same hub key, or a session of its on the hub. A
tamale there too old to be asked doesn't answer, and the pane says to update it. One that
answers that it doesn't know what it was asked for (it was started before an update that
brought it) is passed over for the machine's next, and the pane says what to do there when
none of them knows.
With no session on screen (none
is running, or the one that was has ended) its side says so, as the hub's does. They're
ordinary background sessions: closing the window leaves them running, and `tamale attach`
picks them up in a terminal.

<a id="remote-macs"></a>**Remote Macs** are your other Macs' screens. Each is on its
machine's card: the small screen there puts its picture on the card, and a click on the
picture opens it up. A Mac is matched to its machine by name (the name you gave it, what it
calls itself, its address): "Tony's Mac mini" and `Tonys-Mac-mini.local` are one machine,
punctuation, case and accents aside, and "Tony's Mac mini 2" is another. One added from a
card's **Add its screen…** is that machine's whatever it's called. (A machine listed as
`Mac-735.lan` or the like is a Mac whose tamale is older than this naming: its sessions go
under its screen's card once it's updated and they've been started again.) The two squares by the pane's name (File → Remote Macs,
⇧⌘M) show them all at once where the session is: a live tile for each Mac you've added,
and one for any found sharing on this network. **Add a Mac…** asks its name or address and
its access key, which that Mac shows where its sharing is turned on. The list is kept with
what else the app remembers, and each key in your Keychain. With
[Tailscale](https://tailscale.com) on both Macs, one you've added is reached when you're on
another network too: tamale asks the Tailscale here for the machine with that Mac's name and
remembers its address. A Mac is looked for on this network first, and there when it doesn't
answer within a second and a half. The Mac that's shared may have another VPN up beside
Tailscale: its picture is sent back the way you reached it, not out by the other one (from
0.1.46 on that Mac). The tiles are laid out to fit
the pane, all in sight at once, nine to a page. Under each is its name, a dot for how its
connection stands, and this Mac's camera and microphone where that Mac can take them: dim
while nothing there uses them, outlined when an app there does and they aren't going, lit
when they are. A click on either goes round *Auto*, *On* (a dot on it) and *Off* (struck
out).

Click a tile and that Mac fills the pane, with the keyboard and the pointer its own;
**Minimize** (⌃⌥⎋) makes it a tile again. Over it, **Camera** and **Microphone** say whether
this Mac's go to it (*Auto* sends one while an app there is using it), the next menu how
sharp its picture is, and **More** which of its displays it shows and which shortcuts go
there, with *Disconnect* and *Forget*.

**⌃ with an arrow key goes to the Mac that's open**, so it moves between that Mac's spaces
and opens its Mission Control. Everything else macOS keeps for itself stays with this Mac:
⌘Tab, ⌘Space and a swipe on the trackpad are how you get back out. This takes Accessibility
for tamale on this Mac; until it's allowed the bar has **Allow ⌃ arrows…**. **More** has the
other ways to have it: all of the system's shortcuts while the window is full screen, all of
them always, or none.

Tiles are
small and slow on purpose, a few frames a second without sound, and
slower still while you're on a session or they're on another page; the Mac that's open gets
the full rate and its sound.

<a id="more-screens"></a>A Mac has more screens than one, if you want them: one for a
browser, say, and one for everything else. **+** by its screens, or **More → Another screen of this Mac**, gives it a
screen beside its desktop, as if a monitor had been plugged in to the right of it, and a
tile of its own for it here, named after the Mac ("mini · screen 2"). Up to three beside
the desktop. Each is opened up, minimized and disconnected by itself, and what you type
and click goes to the one that's open; a window is on whichever screen you put it on there,
dragged across from the desktop as to any second monitor. While one is open the bar has
the Mac's screens by number, **1 2 3** and **+** for another: click one, or press ⌃⌥ with its
number, to go straight to it without going back to the tiles. (The keys take what the ⌃
arrows do, and work with that choice.) A screen fits this window when
it's opened up, as the desktop of a Mac with no monitor does. It's the Mac's, with the
Mac's access key: forgetting the Mac takes its screens with it, and a screen's own
**Remove this screen…** (on its tile, or in its *More*) takes the screen from that Mac too,
and the windows on it go to that Mac's desktop; if the Mac isn't connected then, it's told
the next time it is, and a screen another of your Macs is being shown stays. To leave a
screen as it is, with its windows, **Disconnect** it instead: it's there for as long as the
Mac is shared. (A Mac with a monitor of its own drops a screen nobody is looking at after
a few seconds.) Each screen of a Mac shows one viewer at a time, so two of your Macs can be
on two screens of a third. Your camera and microphone still go to the Mac once, not once a
screen: by the one that's opened up, and by its desktop while none is. It takes this version of tamale on the Mac that's shared as well:
one that's older, or a Mac shared by the RemoteMac app, has its desktop only, and the menu
doesn't offer another.

<a id="screens-put-right"></a>The Mac that's shared looks after its screens itself: after
each change it sees that the desktop you're shown is really its main display, with the others
beside it, and puts right what isn't. If it can't, you're shown the display it has of its own,
and a line over the picture says so. **More → Reset its screens…** starts over: every screen
tamale made there goes and is made again, for whoever is looking, while its apps and windows
stay open. **More → Its log…** is what that Mac wrote down of all this, newest first, and
**This Mac's log…**, under *Share this Mac*, the same for this one. It's kept in
`~/.local/share/tamale/remote-macs.log`, half a megabyte at the most with the one before it,
and has displays, times and the names of Macs that connected; nothing typed, copied or shown.
All three take this version of tamale on the Mac that's shared.

What's on the clipboard goes with you: text copied on this Mac is that Mac's to paste once
its screen is opened up, whether it was copied before or after, and what's copied there is
here. Plain text only.

**Share this Mac…**, beside *Add a Mac* and in this machine's ⋯, lets another Mac do the
same with this one. It shows this Mac's access key, what macOS has to allow for it (Screen
Recording, Accessibility) and what has to be installed for a viewer's microphone and camera
to be this Mac's. What's allowed is looked at again every couple of seconds and the moment
the window has the focus back, so a switch turned on in System Settings shows when you
return. Two things macOS does can leave a row saying **Allow…** with its switch on, and the
row says which once you've pressed it: Screen Recording is only told to an app when it
starts, so quit tamale and open it again; and an Accessibility switch can belong to an older
copy of the app, so take tamale off that list, add it again and turn it on. The camera, once
installed and allowed in System Settings, can take the system some seconds to bring up: the
row says *Installing…* until it's there, and what to do if it doesn't come. Handing a
viewer's picture to it also takes tamale being allowed the camera, which is asked for with
the install and has a row of its own if it was refused.

It's [remote_mac](https://github.com/bigmah/remote_mac) in Rust, linked into the app
(`web/src/macs.rs`, over its `remotemac` crate), so a Mac running the RemoteMac app is one
of them, either way round. The Macs talk to each other directly, on one network, never
through a hub. Sound each way is held only as long as the network between them is uneven:
a few hundredths of a second on a quiet one, more for a while after it stalls, and back
down within seconds once it's steady. The pictures aren't in the page: the app draws them over it, each where the
page left an empty box, so nothing of the page can be over one: a dialog takes the pictures
under it away, and the menus over an open Mac are the system's own.
`web/bundle-desktop.sh` puts what macOS asks about in the bundle and, where Xcode and
xcodegen are, the microphone driver; the camera extension takes a bundle signed for a
developer team (`web/macos/sign.sh`). To macOS each build signed ad hoc is another app, so
after a rebuild it asks again for what the last one was allowed, the Keychain included.
The app a release carries has both pieces and is the same app to macOS from one version to
the next: it's signed with the team's Developer ID and notarized
([`web/macos/release.sh`](development.md#the-mac-app-in-a-release)).
To change what's under it, change remote_mac and push it, and point `remotemac` in
`web/Cargo.toml` at that commit; to try one you haven't pushed, point it at
`path = "../../remote_mac/crates/remotemac"` for the time being.

<a id="notifications"></a>**Notifications.** The app posts a notification when a session
in its list comes to wait for you: a dev's work up for your verdict (`Your verdict · T-3`,
under the ticket's title), a tool call to allow, a sign-in that ran out. On this machine or,
with a hub key, any of your others (those say which machine). Each is said once, when it
starts waiting; not for the session you're looking at, which says so itself, and not for
what was already waiting when the app started. A factory with work up for a verdict leaves
it to the dev whose work it is, so one review is one notification. The app looks through
the sessions every 5 seconds (a hub's every 15) whether or not its window can be seen:
minimized, behind other windows or on another desktop is when it matters. On macOS, from
`TamaleWeb.app`, they're the system's own: it asks once whether tamale may send them,
they follow your settings for it, and clicking one brings the app forward, where the list
marks who waits. The app run straight from a build posts them through `osascript`
instead, and on Linux through `notify-send`.

The list is the hub page's, redrawn by the app (`web/src/rail.rs`): a row is the hub's
own, by the hub's own rules (`web/src/rail.css`, kept in step with `hub/static/hub.css`),
and a machine's card is the app's. The session beside it is the page exactly as a hub's
frame holds it, its own name left to the list.

It runs the `tamale` on your search path, or in `~/.cargo/bin`, `~/.local/bin`,
`/opt/homebrew/bin` or `/usr/local/bin`, or `TAMALE_BIN`; opened from the Finder, it runs it
in your login shell's environment, so the session finds `claude` and your keys as it would in
a terminal. A session from a tamale older than `tamale web` can't be opened this way; `/web`
in it still works. `TamaleWeb.app` may use the microphone to talk to tamale with Gemini; run
bare, macOS doesn't let it, and the voice card takes typing. To see from a script that it
works, `--check` prints what the window shows as JSON and quits (the list of sessions, and
on a session the chat, then the code view); `--check-open=<id>` goes to that session from
the list first (one on another machine by its id on the hub), `--check-again` shows the
address it was given a second time, and `--check-run=<file>` runs a script of yours in the
window and prints what it returns (with `--check-again`, once more after the address is
shown again, in the same document, so the script can see a session come back).
`--check-size=<width>x<height>` makes the window that size. A window opened to be checked
doesn't start this machine's standby, unless `TAMALE_STANDBY=on` asks it to. A check's window is often out
of sight, on another desktop or under what's in front, and the page of one runs on all the
same. A check of Remote Macs in a home folder of its own sets `TAMALE_MACS_KEYCHAIN=none`,
which keeps access keys out of the Keychain: such a home has none, and macOS would ask
whoever is at the screen about that. `TAMALE_MACS_DEVICES=stand-in` sends a drawn picture
and a tone in place of this Mac's camera and microphone, which are then never switched on
or asked for; remote_mac's `rmhost --stand-in-devices` is the other end of that, a host
that says it has both and is told on its input when an app there opens one.
`cd web && cargo test` runs the app's tests natively,
the native host's among them. To try the hub's side without touching your own, run a hub
on this machine ([self-hosting](self-hosting.md#try-it-locally-first)) and start the app
with its `TAMALE_HUB_URL` and a key made there.

`tamale web <id>` asks a background session, over its socket, to serve its page if it isn't
already and prints the address; `tamale web new` starts a session in the current directory
first, and `tamale web factory` the factory if it isn't running (a machine has one). Unlike `/web`, the session's terminal goes on showing the conversation, and no browser
opens.

**The code view** is pullspace, a Dioxus app too, drawn in the page by the same module:
`web/` depends on the `pullspace` crate and renders `pullspace::Embedded` with a
`pullspace::Link` to a `pullspace::Host` (`web/src/review.rs`). pullspace asks it for
`snapshot` (each side's files as git blob hashes) and `blobs` (their bytes), which go over
the socket as `ps_snapshot` and `ps_blobs` (`src/web/pullspace.rs`, which runs git as `/diff`
does and hashes working-tree files itself); the page tells it `changed` (read the files
again) and `open` (show this file, at this line) through the link, and it tells the page
`quote` (Ask) and `missing` (an `open` that named no file). The two sides needn't be `HEAD`
and the working tree: a `ps_snapshot` can name a commit (`commit`), which is read against
its first parent, or two refs (`base`, `head`), read from their merge base; pullspace draws
whichever two trees it's handed. The bar that picks (`web/src/ui/codebar.rs`, its state in
`web/src/review.rs`) is the page's own, over pullspace, since pullspace's commit list and
branch compare read GitHub and it never does that embedded; it lists branches with
`ps_refs` and a branch's commits with `ps_log`, and when it picks, tells pullspace
`changed` and then `open`s the first changed file, which pullspace only does by itself the
first time. What the page sends as a ref is only ever handed to git as a revision
(`rev-parse --verify --end-of-options`), and what git made of it, a hash, is all that goes
into another command. Under the bar, pullspace's own bar is the pane's header, and it lays
itself out for the width of its box. The two stylesheets stop at that box, `.pullspace`: pullspace scopes its own to it, and
the server serves `app.css` with every rule kept out of it (`pullspace_embed::css`, from the
`pullspace-embed` crate in pullspace's repository, which also has the message types). Keys
pressed in the code are pullspace's, as they were in a page of its own, except `⌘B`. The
count on the switch is `diff_stat` (`src/web/diff.rs`). pullspace keeps the files it reads
in the browser's own filesystem, which a browser offers only to a secure context; a page
opened at this machine's network address (`/web lan`) is not one, and there it holds them in
memory instead. To change it, change pullspace and push it, point the `pullspace` dependency
in `web/Cargo.toml` and `pullspace-embed` in `Cargo.toml` at that commit, and rebuild
tamale. To try a pullspace you haven't pushed, point both at `path = "../pullspace"` (and
`"../pullspace/crates/embed"`) for the time being.
`cargo test --bin tamale fake_review_page -- --ignored --nocapture` serves a page with a
sample conversation and the code view on a made-up repository (or `TAMALE_FAKE_ROOT`)
to try it in a browser; `TAMALE_FAKE_LAN=1` serves it at this machine's network address
instead, which is how a phone sees it and where the browser withholds storage and the
clipboard; with `TAMALE_HUB_URL` and `TAMALE_HUB_KEY` set it also connects to
that hub and prints a link in. `TAMALE_FAKE_VIDEO=<path>` adds a reply that shows that video,
`TAMALE_FAKE_ARTIFACT=1` one with an artifact, `TAMALE_FAKE_LESSON=1` one with a lesson whose
answers and questions get a canned tutor reply, `TAMALE_FAKE_DOCS=<dir>` a reply for every
file in that directory (an `.openui` file is a document, any other file a whole reply), for
looking at artifacts you've written or collected, and prompts the page sends are printed as
`SEND=…`. `TAMALE_FAKE_REMOTE` (`nokey`, `off`, `connecting` or `on`) is how its remote
button starts, and pressing it changes it; `TAMALE_FAKE_EFFORTS=low,medium,high` makes
it a session whose backend takes only those efforts.
