# Development

## Building

`cargo install --path . --locked` builds a release binary and installs it as
`~/.cargo/bin/tamale`, so `tamale` works from any directory. `--locked` builds with the versions in
`Cargo.lock`; without it, `cargo install` ignores the lockfile and resolves the newest compatible
versions of every dependency, which can differ from what the repo is tested with (or need a newer
Rust than you have). The installed copy doesn't track the repo: after changing the code, run it
again to update it. `cargo uninstall tamale` removes it.

To skip reinstalling, symlink the build output instead, and every `cargo build --release` updates
the `tamale` command (a broken build then breaks it too):

```sh
ln -sf "$PWD/target/release/tamale" ~/.cargo/bin/tamale
```

During development, `cargo run --release -- <args>` works in place of `tamale <args>`.
`cargo run --release -- --local` builds the desktop app as well (`web/`, which tamale's own
build leaves alone) and opens it: see [the desktop app](web.md).

### The Mac app in a release

A release's Tamale.app (what `install-app.sh` and `tamale update` put on a Mac) isn't built
by GitHub with the rest: it's signed with the developer team's Developer ID, which only a
Mac whose Xcode is signed in to the team can do. Once a release is out, the tag pushed and
GitHub's build of it done, on that Mac and with the tag checked out:

```sh
TAMALE_TEAM=<team id> sh web/macos/release.sh --publish
```

builds the app (`web/macos/package.sh`, with the camera extension in it), has Xcode sign it
and Apple notarize it, and adds it to the release as `Tamale.zip`. Without `--publish` it
stops at `target/app-release/Tamale.zip`. Until a release has its app, the installer and
`tamale update` go on with the newest release that has one. The script's own comment says
what it needs: Xcode, xcodegen, and notary credentials in the keychain.

### Building the browser apps

tamale serves two apps that run in the browser, both Rust compiled to WebAssembly: the `/web`
page (`web/`, with pullspace in it) and the `/browser` client (`browser/client`). `build.rs`
builds them as part of every `cargo build`, so nothing built is checked in and there's nothing
else to install or run. Each is a cargo build of its own for `wasm32-unknown-unknown`, always in
release, into `target/ui` (shared by every profile); then wasm-bindgen, as a library
(`wasm-bindgen-cli-support`, which must match the `wasm-bindgen` both crates pin), writes its
script, with the JavaScript modules its crates bring folded in, and `src/web.rs` and
`src/browser.rs` embed the results from `OUT_DIR`. `rust-toolchain.toml` has rustup add the
wasm target; the first build takes a minute or two longer for it, and later ones rebuild the apps
only when `web/`, `browser/`, `openui/` or `core/` change. They're built small rather than fast
(`build.rs` passes the profile), since `web/`'s own release profile is also the desktop app's. `cargo check`, clippy and rust-analyzer run `build.rs`
too.

## Testing the hub

`cargo test -p tamale-hub` runs the hub in-process with a fake agent through the whole ticket,
cookie, tunnel and socket flow, and the rejections. Against a deployed hub:

```sh
TAMALE_HUB_URL=wss://tamale-hub.com TAMALE_HUB_KEY=thk_… cargo test -p tamale real_hub -- --ignored
```

## Layout

What every front end shares:

- `core/` (`tamale-core`) – what tamale, its terminal UI, the web UI and the desktop app
  all use, so none of them has a copy of its own: the messages a session and whatever looks
  at it exchange (`wire`), the end-to-end encryption between them across a hub, both ends
  of it (`e2e`), the list of sessions running on this machine as `tamale ls --json`
  prints it (`local`), a key's sessions on every machine as a hub lists them (`hub`), and
  what this machine is called to a hub (`machine`, the one part left out of a page).
  It touches no terminal or browser, so it builds for WebAssembly as well

Starting up and the terminal:

- `src/main.rs` – startup, terminal setup, event loop and one-shot output
- `src/cli.rs` – command-line parsing and overrides
- `src/config.rs`, `config/default.toml` – typed settings, defaults, file discovery and merging
- `src/screen.rs` – where the TUI is shown: this terminal, or the one attached to a background
  session
- `src/background.rs`, `src/background/` – sessions that outlive their terminal: the server
  that owns one, and the client that attaches to it
- `src/workspace.rs` – the working directory and the directories added to it
- `src/session.rs` – saving, listing and loading sessions
- `src/secure.rs` – keeping tamale's secrets from the programs it starts, and its files private
- `src/clipboard.rs` – system clipboard access
- `src/update.rs` – `tamale update`
- `src/power.rs` – noticing that the computer slept, waiting for its network, and keeping it
  awake while there's work

The app:

- `src/app.rs` – conversation state and agent event handling
- `src/app/{input,commands,sessions,view,help}.rs` – key/clipboard input, commands and pickers,
  session actions, rendering and help content
- `src/app/{markdown,transcript,activity}.rs` – assistant markdown as styled lines, the cached
  transcript, and the indicator of what a run is doing
- `src/app/{approval,question,rewind}.rs` – the approval and `ask_user` popups, `/undo` and the
  rewind picker
- `src/app/{backends,dir_browser,goal}.rs` – `/backend` and `/login`, `/add-dir`'s browser, and
  `/goal`
- `src/app/diff.rs` – the `/diff` viewer: file tree, diff rendering and navigation;
  `src/app/diff/history.rs` is the bar and lists that pick a commit or two branches
- `src/app/artifact.rs` – artifacts in the terminal: the viewer, its keys and what its controls
  do; `src/app/artifact/` draws them (`render.rs` the components, `charts.rs`, `diagram.rs`,
  `block.rs` how they're laid out). To look at real ones, `TAMALE_ARTIFACTS=<dir>
  TAMALE_SHOW=<name> cargo test real_artifacts -- --ignored --nocapture`
- `src/app/prompts.rs` – prompt history for ↑/↓ recall
- `src/app/{background,remote}.rs` – `/sessions`: the other sessions on this machine, and
  driving one on another machine
- `src/syntax.rs` – the syntaxes code is highlighted with, in the terminal and the web UI

The agent:

- `src/agent.rs` – agent turns, tool execution and compaction
- `src/agent/{request,reasoning,prompt,models}.rs` – streaming/retries, reasoning settings,
  instruction loading and model metadata/cost estimates
- `src/backend.rs` – backend selection (API, Claude Code, Codex or Antigravity) and dispatch
- `src/backend/claude_code.rs` – running `claude -p`, its sign-in and stream translation
- `src/backend/codex.rs` – running `codex exec`, its sign-in, event translation and usage
- `src/backend/antigravity.rs` – running `agy` with stream-json and a generated agent, its
  sign-in (checked over ACP), event translation and models
- `src/backend/cli.rs` – what those three share: running a CLI for a turn, signing in and out,
  and replaying a conversation it doesn't hold
- `src/backend/compat.rs` – providers that speak OpenAI's Chat Completions API
- `src/backend/logins.rs` – the Claude Code, Codex and Antigravity logins offered in the picker
- `src/backend/mcp.rs` – the local MCP server that offers tamale's tools to Claude Code, Codex
  and Antigravity
- `src/backend/subagent.rs` – the `agent` tool: running a subagent on the current backend
- `src/tools.rs` – tool definitions and implementations
- `src/tools/search.rs`, `src/tools/web.rs` – built-in repository search and web tools
- `src/tools/shell.rs` – running `bash` commands in a process group
- `src/tools/ask.rs` – the `ask_user` tool
- `src/permissions.rs` – permission modes and allow/deny rule matching
- `src/checkpoint.rs` – file snapshots for `/undo` and `/rewind`
- `src/diff.rs` – running and parsing `git diff` for the diff viewer; `src/diff/history.rs` lists
  branches and commits, for it and the web UI's code view
- `src/worker.rs`, `src/app/worker.rs` – workers: the `worker` tool (a worktree and a
  background session for a spec, waited on), and a worker session's side (its prompt and the
  summary it hands back)
- `src/chef.rs`, `src/chef/{hub,boards}.rs`, `src/app/chef.rs` – the tamale chef: its tools
  and prompt, reaching sessions through the hub, reading factories' boards, its kitchen panel
  and every session's side of a side question
- `src/dev.rs`, `src/app/dev.rs` – devs: a dev's two tools and its instructions, and where it
  is with its ticket (its phase), which its tool calls and the verdicts it's sent move
- `src/tickets.rs` – `create_tickets`, `read_tickets`, `edit_ticket` and `tamale tickets`:
  this machine's factory board from any session or script, asked of the factory when it
  runs and read or written under its lock when it doesn't.
- `src/factory.rs`, `src/factory/`, `src/app/factory.rs` – the tamale factory: the board and
  the devs (`Shop`, shared by the agent's tools, the page and the terminal's panel), the
  board on disk (`board.rs`), a connection to each dev, on this machine or through the hub
  (`reach.rs`), a ticket drafted from a note (`draft.rs`: what's asked of a look-only run,
  and reading its answer), the user's calendars (`calendar.rs`: their addresses and fetching
  them; `calendar/ics.rs`: reading what a feed says), and a factory with made-up devs,
  tickets and meetings for looking at its page
  (`stand_in.rs`, with `fake_factory_page` and `fake_dev_page` in `src/web/tests.rs`)
- `src/prs.rs`, `src/prs/`, `src/app/prs.rs` – pull requests: the desk that looks at GitHub and
  answers the page and the agent, the only place `gh` runs (`gh.rs`, which can't write), what's
  new and where it goes (`inbox.rs`), a pull request's code (`code.rs`), its reviewer and what
  it may read (`reviewer.rs`), and a made-up GitHub for the tests and for looking at the page
  (`stand_in.rs`, with `fake_prs_page` in `src/web/tests.rs`)

In a browser:

- `src/browser.rs`, `src/browser/` – `/browser`: the local server, the page, the backend
  that records changed cells, and input translation
- `browser/protocol` – the screen cells and input tamale exchanges with its browser client,
  and with a terminal attached to a background session
- `browser/client` – the browser client (Rust, compiled to WebAssembly by `build.rs`)
- `src/web.rs`, `src/web/` – `/web`: the server and its requests, the page's HTML and CSS,
- `web/` – the `/web` app (Rust and Dioxus, with pullspace, the code view, drawn by it from
  the `pullspace` crate). A factory's board is `web/src/board.rs` (its state and what it
  asks of the factory) and `web/src/ui/factory.rs` (the columns, the dialogs, and a dev's
  verdict card), its calendar is `web/src/calendar.rs` (days, what goes on each, and asking
  for the meetings) and `web/src/ui/calendar.rs`, and the pull requests are `web/src/prs.rs` and `web/src/ui/prs.rs`. One crate, two targets: compiled to WebAssembly by `build.rs` it's
  the page; compiled for this machine (`cd web && cargo run --release`, or
  `web/bundle-desktop.sh`) it's the desktop app, the same components in a window, with the
  list of sessions a hub's page has beside them (`web/src/rail.rs`, with the hub's rules in
  `rail.css`). `web/src/host/` is what differs: `web.rs` reaches the browser, `native.rs`
  this machine (with `local.rs`, its background sessions, `hub.rs`, your other
  machines' through a hub: that list is of both, and `notify.rs`, the system's
  notifications), and `web/src/desktop.rs` is the app's window and menu.
  `web/src/macs.rs` is [Remote Macs](web.md#remote-macs), on a Mac only: your other Macs'
  screens over the `remotemac` crate, which draws them above the page. What the window
  draws from only runs on once each change has been drawn, which a window out of sight
  doesn't do: anything that has to go on while it's hidden (the watch for sessions that
  wait, in `rail.rs`) is a task of its own, not one of the window's
- `src/web/{mirror,render,artifacts}.rs` – what each tab was last sent, markdown and code as
  HTML, and the artifacts a reply ends in
- `openui/` – OpenUI Lang, the language artifacts are written in: its parser, evaluator and
  tamale's component library (the renderer, shared by the web UI and the artifact viewer, is `openui/dioxus`; the
  terminal's is `src/app/artifact`)
- `src/web/{pullspace,diff}.rs` – reads of the workspace's files, for the code view, and of its
  changes
- `src/web/wire.rs` – the `/web` messages tamale reads as well as writes (status, approval,
  entries), which are `core/`'s types, and an entry read from another session back as a
  transcript holds it, for `src/remote.rs`
- `src/web/fixtures.rs` – keeps the samples the iPhone app is tested against current
- `src/app/web.rs` – what the web UI shows of the session, and its input back to the app

Remote access:

- `src/web/relay.rs`, `src/web/e2e.rs` – `/remote`: the session's connection to a tamale-hub,
  and the end-to-end encryption over it (`core/`'s, with what's tamale's own beside it)
- `src/remote.rs` – driving a session on another machine through the hub (the hub's list of
  them is read by `core/`'s `hub`, which the desktop app reads it with too)
- `hub/` – tamale-hub: `src/main.rs` is its command line, `src/state.rs` its keys,
  `src/serve.rs` and `src/serve/` the relay, and `static/` its page
- `hub/protocol` – the frames tamale and tamale-hub exchange, and what's derived from a key
- `apple/` – the iPhone app (see [`apple/README.md`](../apple/README.md))

## Performance

The TUI caches styled transcript lines and wrapped row offsets, renders only the
visible slice, and updates the unfinished Markdown line as text streams in. Token
bursts share redraws capped near 60 fps; the idle screen does not redraw. Web tools
reuse HTTP clients and connection pools. `--help` skips async runtime initialization.

Reproduce the local CPU/I/O benchmarks without an API key or network requests:

```sh
cargo test --release perf_ -- --ignored --nocapture --test-threads=1
```

On the development Mac, a 1,000-turn transcript at 120×40 went from about 25 ms to
0.11 ms per typing/redraw frame. Streaming into a 5,000-line response takes about
0.09 ms per frame. Listing 30 sessions totaling 60 MB went from about 7.6 ms to
0.5 ms with cached metadata. These measure local rendering/listing work; API and
terminal display latency are separate. Initial layout and terminal resizing still
process the transcript once.
