# tamale for iPhone

A native companion app for tamale sessions reached through a tamale-hub: see what a session is
doing, answer approvals and send prompts from your phone, with artifacts kept on the phone. It's
in this repo under [`apple/`](../apple); the plan behind it is [`apple/ios.md`](../apple/ios.md).

It isn't on the App Store or TestFlight yet, so for now you build it from source onto your own
phone (below).

## Using it

1. On your computer, open your hub's site (tamale-hub.com, or your own) and show your key's QR
   code (**Show**).
2. In the app, tap **Add a key** and point the camera at the code. Or paste the key (`thk_…`); a
   bare key is for tamale-hub.com unless you change the hub.
3. Your sessions are listed, every key's together, under the machine they run on: its
   [factory](#the-factory) and devs first, then the others, waiting for approval first, then
   busy, then the rest. Pull to refresh; the list also refreshes every few seconds while it's
   open. (A machine's [standby](remote-access.md#the-standby), which the desktop app keeps
   on the hub to be asked for sessions, isn't one and isn't listed.)
4. Tap one to open it. The conversation streams in over the same end-to-end encrypted channel the
   web page uses. Send prompts (they queue while tamale is working), stop a run with the stop
   button, and answer approvals with **Yes**, **Always** or **No** (with a reason). When the agent
   asks questions, a card shows them: tap an option (or several, on a multiple choice) or type
   your own answer, then **Next** and **Send answers**. A session with
   `[hub] e2e = false` only opens in a browser: the app takes nothing unsealed.
5. **Close** a session by swiping it left in the list, long-pressing it, or from the session's
   menu. It ends on its machine as `tamale kill` would there, mid-turn if need be, and stays saved
   for `tamale --continue`.
6. The **Chef** section at the top says whether the [tamale chef](chef.md) is **ON** or **OFF**.
   **Stop** on its row (or the ⏻ button in its bar) stops it; it stays saved.

**Long sessions** open at the end, with a loading bar while the conversation comes in. Earlier
messages load as you scroll up to them. This needs a current tamale on the session's machine; an
older one sends the whole conversation up front.

**Changes** (the ± button at the top of a session) shows the session's uncommitted work, like
`/diff` in the terminal: a tree of the changed files, then each file's diff with the changed part
of each line highlighted. Tap an **unchanged lines** row to open more of them, or use the menu to
show the whole file or stop wrapping lines. The arrows step between files and changes. Tap a line
to select it and another to stretch the selection, then **Ask** to quote those lines into the
composer. This also needs a current tamale.

The **artifact button** next to the composer sends "Can you generate an artifact for this?" with
one tap. It hides while you're typing.

**Artifacts** show inline at their own height; tap the title for full screen, where the page gets
the whole display. The bar at the bottom hides as you scroll down and comes back when you scroll up
or tap the handle left in its place; pull down from the top of the page to close. From the bar you
can share the HTML, export a PDF, or **Revise** (which starts the prompt in the composer). The session menu
has the **gallery** of every artifact the project's sessions saved. Each artifact you open is kept
in the **Library**, readable offline and after the session ends.

**Scanning a terminal's code.** The QR code `/remote` shows in the terminal
(`https://<hub>/open/<sid>`) opens that session when scanned from **Add a key**. With universal
links set up (below), the iPhone camera opens it in the app directly.

**Keys** lists the keys on this phone. Removing one only forgets it here: rotate or delete it on
the hub's site to revoke it everywhere. **Require Face ID** asks for Face ID or the passcode
whenever the app opens.

**Talking with Gemini about an artifact.** Paste your own `GEMINI_API_KEY` (from
[AI Studio](https://aistudio.google.com/apikey)) under **Keys › Gemini**; `GEMINI_API_KEY=…` as
copied from a `.env` file works too. Then the artifact viewer's bar has a waveform button that
starts a voice conversation through Gemini's Live API. Gemini gets the page's text (and its HTML
when it's not too long), hears you, and answers aloud. Talk over it to interrupt, mute the mic,
or type a question instead. Both sides are transcribed as you go. By default the app uses the
newest conversational Live model your key can use; you can pick a model and a voice in Keys.

**Talking to a session.** With a Gemini key saved, a session's toolbar has the same waveform
button. Gemini can then drive that session for you: ask "is there a compilation error?" and it
sends tamale a prompt, tells you it has, and when tamale's turn ends it tells you how it went. It
can read the conversation, check the status, look at the uncommitted changes, interrupt, and
answer tamale's questions. When tamale asks permission, Gemini reads the request out and answers
only after you say yes or no. It never picks "always"; that's on the card, for you to tap. The
conversation keeps going with the screen locked. The web UI has the same conversation (see
[Web UI](web.md#web-ui)); its key is kept by tamale rather than on the phone.

## The factory

The [tamale factory](factory.md) and its devs are listed first under their machine: the list
has a section for each machine, with its factory (🏭) at the top, then its devs (marked
**dev**), then its other sessions. A factory's or a dev's row says what's waiting on you, as
the hub's page does: "1 for your verdict · 2 working".

**The board.** A factory's session opens on its board; the **Board / Chat** switch under the
top bar goes to its conversation and back. The board has a section for each place a ticket can
be (Backlog, In progress, Review, then Shipping and Failed when there's something in them,
and Done), its devs under them, and at the top what needs a look, the trash and **+ Ticket**.
With tickets for more than one repository, each section has them together under its name.
Each ticket says who has it, the latest word on it, and what its dev is doing now. Long-press
one for its quick actions (**Pick up**, **Start**, **Take back**, **Move to trash**…); tap it to
open it:

- **What it asks for**: project, repositories, effort, description, acceptance and ship plan.
- **The dev's review**, with its artifact, what was sent back so far, and what was asked of
  the dev. **Ask** puts a question to the dev about it; the answer shows under the review.
- **What can be done with it** where it is: pick the dev it goes to (or **Start a new
  dev…**), **Start** or **Start again**, **Take back**, and from the ⋯ menu **Edit**, **Move
  to…** and **Move to trash**.
- **The verdict**, on a ticket up for review: **Go** asks once more ("Ship it by the ticket's
  ship plan?") before it ships; **No go…** takes your feedback first, which a fresh worker gets.

**+ Ticket** writes a new one (title, project, effort, where it goes, repositories,
description, acceptance and ship plan). Its form has **Needs your review**: off, the ticket
ships as soon as its dev is done, without waiting for your go (the dev still writes its
review, to read afterwards), and its card says it ships without review. **Devs** lists the board's, the factory's own machine
first: take on a dev that's running on the factory's machine but not on the board, start one
in a repository there, start a stopped one again, or remove one (its session keeps running).
A dev on another of your machines is for the factory there. The **trash**
puts a ticket back where it was, or deletes it for good. When the factory can't do something
it says why.

**A dev's session** shows its ticket and where it is under the top bar. When its work is up
for review, a card above the composer asks for the verdict: **Go** (asked once more) or **No
go…** with feedback, as the dev's own page does. **Review** reads what the dev wrote.

The board has no code view: read a change on the factory's page, in a browser or the desktop
app.

## What it keeps, and where

- **Keys**: only in the Keychain, readable on this device while it's unlocked, never backed up or
  synced. The hub only ever sees the auth value derived from a key, as with the web page.
- **Gemini key**: in the Keychain the same way. It goes only to Google. So does your voice while
  a conversation is open, the text of an artifact you talk about, and, when you talk to a
  session, what Gemini reads of it (the conversation, status and changes, decrypted on the phone).
- **Artifacts**: in the app's container, encrypted while the phone is locked (data protection
  `complete`).
- Artifacts are drawn by tamale's own renderer (the web UI's, as WebAssembly in the page it sends), each in its own web view with no storage,
  no cookies, no access to the app, and the same content security policy. Links open in Safari
  after asking.

## Building it onto your iPhone

You need a Mac with Xcode 16 or later, [XcodeGen](https://github.com/yonaskolb/XcodeGen)
(`brew install xcodegen`) and an Apple developer account signed in to Xcode (a free one works,
with the limits below).

```sh
cd apple
xcodegen generate
open Tamale.xcodeproj    # set your team under Signing & Capabilities, then Run on your phone
```

Or from the command line, with the phone connected and unlocked (see
[`apple/README.md`](../apple/README.md) for options):

```sh
apple/scripts/device.sh                       # the team in apple/project.yml
apple/scripts/device.sh --personal-team TEAM  # a free team: no universal links, 7-day profile
```

## Universal links

For the terminal's `/open/<sid>` links to open the app, the hub serves
`/.well-known/apple-app-site-association` naming the app (`tamale-hub serve --apple-app-id
<team id>.<bundle id>`), and the app lists the hub's domain under associated domains
(`apple/project.yml`). A free developer team can't use associated domains; scanning the code from
**Add a key** works either way.
