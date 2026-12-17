# Remote access

tamale-hub is a small relay that makes tamale sessions reachable from a phone or another
computer, wherever they run, without port forwarding or a VPN. Each tamale connects **out** to
the hub with a key; a browser holding the same key lists the sessions and opens one in tamale's
own web UI. tamale uses [tamale-hub.com](https://tamale-hub.com) unless you
[host your own](self-hosting.md).

```
https://tamale-hub.com             the hub's pages: making keys, session list, /open/<sid>
https://<sid>.tamale-hub.com       one session, its own origin; its page comes from that tamale
wss://tamale-hub.com/agent         where tamales connect
```

How the encryption was designed, and what it protects against, is in [`e2e.md`](../e2e.md).

## Using it

1. **Make a key** on the site. It's made in your browser, and the hub never sees it.
2. **On each machine that runs tamale**, set it and run `/remote` in tamale, or pick the **Remote**
   tab in its footer:

   ```sh
   export TAMALE_HUB_KEY=thk_…
   ```

   tamale never makes a key: without one, `/remote` says where to get one. It connects to
   tamale-hub.com unless `[hub] url` or `TAMALE_HUB_URL` says otherwise. It shows the session's
   QR code; `esc` goes back to the TUI and stays connected, and the footer's tab says **Remote
   on**, **connecting** or **off**, and how many are viewing. `/remote` or the tab shows the code again. `/remote off`, or `x` on that
   screen, disconnects, and `[hub] connect = "auto"` connects on startup.
   In [the desktop app](web.md) and the `/web` page, the globe in a session's top bar does
   the same for a session that's already running: a click connects it, and once it's on
   gives its link to copy, to open, and **Turn off**; without a key it takes one pasted
   from the site.
   `tamale web new --remote` starts a background session that's connected from the start
   (it's what [the desktop app](web.md)'s **Remote** switch runs), and a
   [worker](tools.md#workers) a connected session starts is connected too.
3. **On your phone**, scan the key's QR code from the site, once. Your sessions are listed
   there; tap one to drive it. Add the page to the home screen for an app-like icon, or use the
   [iPhone app](ios.md), which keeps the key in the Keychain and artifacts on the phone.

The site lists your sessions beside the one you're in, and sessions you've opened keep running
behind it (the four most recent), so switching back is instant. `Alt+↑`/`Alt+↓` moves between
them and `Alt+1`–`9` jumps. Drag the line beside the list to resize it, or all the way left to put
it away; a click on the line brings it back, and a double-click resets it. Each session still runs
on its own origin, in a frame only the hub's own page may embed.

The site's **Show** button brings a key's export line and code back on a browser that holds it,
which is how a second machine gets it. **New key** replaces it, and every machine and browser
using it needs the new one. **Delete** ends it.

Keys made on the site are limited to 5 new keys per IP per day. Keys that never connect are
deleted after 7 days, and keys unused for 90 days are deleted too.

A machine is listed by the name its system gives it. On a Mac that's the name it has on its
network, with `.local` (`Tonys-Mac-mini.local`: the local hostname under System Settings →
General → Sharing, which `scutil --get LocalHostName` prints), so it's the same wherever
the Mac is, and it's what the desktop app matches a Mac's screen to. Anywhere else it's the
system's host name. Set `TAMALE_HOST_NAME` where its tamale runs to have it go by another,
everywhere; the desktop app can also [call it something](web.md#machines) for itself.

A Mac used to be listed by its host name, which on most networks is whatever the router
handed it (`Mac-735.lan`) and changes with the network. A session started before the
update keeps that name until it ends; what was kept under it (a factory's devs, a name the
app gave the machine) is carried over to the new one.

## Starting sessions on another machine

[The desktop app](web.md#starting-on-another-machine) starts a session, the factory or
your [pull requests](prs.md) on any machine that's on your hub, from that machine's card. The request
goes to that machine over an encrypted channel of its own, as a prompt typed there would,
so the hub can't make one up or read where it's for; the tamale there starts the session in
the folder asked for, connected to the hub, and says which one it is. Whoever holds the key
could already run commands on that machine, so this gives a key nothing it didn't have.

<a id="the-standby"></a>What's asked is one of that machine's sessions, if it has one
connected, and otherwise its **standby**: a background tamale that's on the hub for nothing
else. It runs no turn, needs no backend, sits in your home folder and is in no list of
sessions, on any machine, in a terminal, a browser or on the phone; all it does is answer
when another machine asks for a session or the factory, which it starts as `tamale web new
--remote` and `tamale web factory` would, on the backend that machine is set up with, and
list the machine's folders for the app's box to choose where. So a
machine can always be started on, not only while something happens to be running there.

- **With the desktop app open** on a machine that has a hub key, there's nothing to do: the
  app starts that machine's standby and keeps it running (`TAMALE_STANDBY=off` in its
  environment tells it not to).
- **On a machine without the app** (a server, a Mac you only ssh into), run `tamale standby`
  once it's up, at login say. It starts the standby if it isn't running and returns;
  `tamale standby off` stops it. It takes `TAMALE_HUB_KEY`, and says so without one.

The standby stays until it's stopped, the machine restarts, or the hub turns its key away.
An update replaces it: what's running goes on as the version it was started with, so a
standby from before one couldn't start what's new. `tamale update` puts a new one in its
place, the desktop app does when it's next opened, and so does `tamale standby` by hand,
whenever the one that's running is older. Your sessions are left as they are, and go on as
the old version until they end; one that's asked for something it doesn't know of is passed
over for the next, the standby among them.
`tamale ls --json` lists it, marked `"standby": true`; `tamale ls` doesn't.

## An isolated machine

A machine can be told to leave your others alone while they go on reaching it: a Mac mini
that only does work, say, which has no business looking at the rest. On it, the lock on
this machine's card in the desktop app turns that on (and off), or:

```sh
touch ~/.local/share/tamale/isolated     # rm it to undo; TAMALE_ISOLATED=1 does it for one process
```

Then tamale there lists and opens only its own sessions: `/sessions`, a chef's view and the
app's list show nothing of your other machines, its factory hands tickets only to its own
devs, and the app doesn't look at your other Macs' screens. Its own sessions still connect
to the hub, and so does its [standby](#the-standby), so the machine you work from sees
them, opens them and starts more there.

**It's that machine's own promise, not a wall.** It still holds the key, which is what
reaches the rest: a tool run there, or anyone at its keyboard, can use the key by hand. A
machine that must not be *able* to reach the others gets [a key of its own](#what-a-key-gives-access-to),
which you then add to the browser or app you watch from.

## The chef

`tamale chef` (or `/chef` in any session) starts the [tamale chef](chef.md), an agent you can ask
about all your sessions on the key: what they're doing, which need you, and questions they answer
on the side without it touching their conversations.

## Driving a session from a terminal

With `TAMALE_HUB_KEY` set, `/sessions` or the footer's **Sessions** tab also lists your sessions on
other machines. (So does [the desktop app](web.md)'s list, where one opens as the page the site
shows.) `Enter` opens one in place of this session, which goes on behind it: its transcript,
its approvals, and a prompt that sends there, slash commands included. `esc` interrupts it if it's
working, and otherwise comes back; `ctrl+c` always comes back, leaving it running. `x` on one in the
list stops it, as `tamale kill` would on its machine (twice if it's mid-turn): it stays saved there,
for `tamale --continue`.

A session can also be closed from the web: the ⏻ button in its top bar (or `/quit` there), or the
× beside it in the site's list. Each asks first.

A session that ends (closed from a terminal, the web or the iPhone app, `/quit`, `tamale kill`) tells the
hub, which drops it from the list straight away. One that just loses its connection is listed as
offline for up to a week, in case it comes back. The × beside an offline session in the site's list
removes it, and **Clear offline** under the list removes them all; one whose tamale reconnects later
is listed again. (`POST /api/sessions/forget {"sids": [...]}` does the same, and only drops offline
sessions under the caller's keys.)

It uses the same encrypted channel as a browser, and refuses anything unsealed, so a session with
`[hub] e2e = false` only opens in a browser. Replies to prompts sent from a terminal are ordinary
ones rather than artifacts. An artifact someone else asked for shows as one line with its title, and
opens in the web UI.

## What a key gives access to

**A key gives access to every machine that uses it.** Treat it like an SSH key. A compromised
machine exposes the others on its key: in tamale's default `auto` permission mode, whoever holds
the key can run commands on them without approval. tamale keeps the key out of the environment of
what it runs, so it doesn't turn up in a transcript by accident, but tools run as you and can read
it wherever else you keep it, like your shell profile, so a prompt injection could steal it. **So machines you trust alike share a key, and a throwaway VPS
gets its own.** A browser can hold several, and the list merges them.

## What encryption covers

Sessions are end-to-end encrypted between tamale and the browser, and the hub only moves opaque
bytes: it can't read prompts, replies, tool output, files, artifacts, titles or directories, and
can't forge messages, so it can't type a prompt or approve a tool. `[hub] e2e = false` turns this
off, for debugging. Whether a session is encrypted is only the hub's word, so the terminal, the
desktop app and the iPhone app refuse anything unsealed: such a session only opens in a browser.

**What it doesn't cover:** the hub still serves the page code, so someone in control of it could
change that code to steal a key the next time a page loads, or as one is made. It still sees
metadata (which sessions exist and when, from which IPs, busy or not, which one is the
[chef](chef.md) and which a machine's [standby](#the-standby), message sizes and timing).
And it can't protect a compromised laptop or phone. Details are in [`e2e.md`](../e2e.md).
