# Keys and commands

- `Enter` send · `Alt/Shift+Enter` or `Ctrl+J` newline
- Typing `/` lists the commands that match, with the rest of the first one in grey after the
  cursor. `Tab` (or `→`) fills it in, `↑/↓` pick another, `Enter` runs the one that's lit and
  `Esc` hides the list. After a command, the list has what it can take (`/effort h` offers
  `high`); there `Enter` sends what you typed unless you've picked a row
- `Ctrl+T` makes the prompt box taller (half the screen, growing with what you type) for
  writing longer prompts; `Ctrl+T` again shrinks it back to fit (up to 10 lines)
- `/prompt [lines|+|-|reset]` sets how tall the prompt box is at least, in lines (it still
  grows with longer prompts). Vim mode has its own size, 4 lines by default; `prompt_lines`
  and `vim_prompt_lines` under `[ui]` keep them
- `/vim [on|off]` toggles vim-style editing in the prompt (`vim = true` under `[ui]` keeps it
  on). The prompt edits like a small file, with line numbers down the side:
  - **Insert mode** (where it starts): `Enter` starts a new line, indented like the one
    before; `Tab` indents by four spaces. A one-line `/command` still completes with
    `Tab` and runs with `Enter`.
  - **Sending**: `Esc` then `Enter` (Normal mode), or `:w`. `Esc` in Normal mode interrupts
    the agent. The next prompt starts in Insert mode.
  - **Normal mode**: `h j k l`, `w b e W B E`, `0 ^ $`, `gg G`, `{ }`, `f t F T ; ,`, `%`;
    the `d`, `c`, `y`, `>`, `<` and `gq` operators with motions, counts (`d2w`, `3dd`) and
    text objects (`iw aw ip ap i" a" i( a( i[ i{`…); `x X D C s S Y r J ~ p P`; `.` to
    make the last change again; `u` and `Ctrl+R` to undo and redo; `v` and `V` to select.
    `j`/`k` stay in the prompt (`↑/↓` still recall earlier prompts).
  - **Formatting**: `>>`/`<<` indent and outdent lines; `gqq`, `gqip` or `gq` on a
    selection rewraps to 80 columns, keeping list items (`- `, `1. `) and their hanging
    indent, and leaving headings, tables and code blocks alone.
  - **Ex commands**: `:N` goes to line N, `:s/pattern/replacement/[gi]` substitutes on the
    cursor's line and `:%s/…` on every line (regular expressions; `\1` and `&` in the
    replacement), `:q` clears the prompt (`u` brings it back).
- `↑/↓` move between lines of the input; on the first/last line they recall earlier
  prompts (past the newest, your unsent draft comes back). Prompts are remembered per
  working directory across sessions in `sessions/.prompts.jsonl`.
- **Typing while the agent works**: `Enter` queues the message (shown above the input as
  `⧗ queued`). It's delivered to the model with the next tool result, on every backend,
  and appears in the chat at that point; `/undo` puts it back in the input box with the
  turn's prompt. Messages still queued when the turn ends are sent as the next prompt.
  Slash commands still run immediately.
- `↓` past the end of the prompt focuses the footer's tabs: **Sessions**, **Remote**, **Web** and **Diff**. `←/→` picks one, `Enter` opens it, and `↑` or `Esc` goes back. `↓` again moves to the row below, with the **backend** and **model**: `Enter` opens that one's picker. Clicking any of them works too
- `Esc` interrupt the agent; queued messages that weren't delivered return to the input box
- `Shift+Tab` cycle the permission mode (see [Permissions](permissions.md))
- `Ctrl+G` open the effort picker, as `/effort` does
- `Ctrl+Y` open the newest artifact, as `/artifacts` does
- `PgUp/PgDn`, `Shift+↑/↓`, mouse wheel scroll (a scrollbar and "↓ N more lines" badge show while scrolled up)
- Mouse wheel scrolling is **on by default**, alongside copy/paste. Hold your
  terminal's mouse override modifier while dragging to select text (usually Shift;
  Option in iTerm2), then use its copy shortcut (`Cmd+C` on macOS, usually
  `Ctrl+Shift+C` on Linux). `/copy` copies the latest reply without selecting it.
- Paste with your terminal's shortcut (`Cmd+V` on macOS, usually `Ctrl+Shift+V` on Linux),
  `Ctrl+V`, `Shift+Insert`, or `/paste`. Multi-line text is inserted without sending;
  press Enter when ready. A big paste (10+ lines or 1000+ characters) shows as
  `[Pasted text #1 +42 lines]` and is sent in full; Backspace removes it whole.
- `/copy` copies the latest assistant reply, preserving Markdown and code. `/copy all`
  copies all user and assistant messages. `Ctrl+Shift+C` also copies the latest reply
  if your terminal forwards that shortcut to the app.
- `/mouse [on|off]` toggles mouse capture for wheel scrolling. `/mouse off` allows
  selection without a modifier; `/mouse on` restores wheel scrolling. Clipboard
  commands and bracketed paste work in either mode.
- `Ctrl+C` during a turn detaches and leaves it running (see
  [Background sessions](sessions.md#background-sessions)); otherwise clears the input, then quits.
  With `--foreground` it interrupts a turn instead
- `/detach` leaves the session running in the background, whether a turn is running or not
- `/verbose [on|off]` toggles verbose output. Off by default: each step shows as one line
  (its description) with no output, and only the last 5 steps of a run are shown. Verbose shows
  every step with the full call and an output preview.
- `/help` opens a scrollable popup listing all commands, keys and tools
- `/model` opens a model picker (the backend's live list: the Anthropic API's, Codex's, Antigravity's or a
  provider's; type to filter, Enter to switch), in the terminal and in the web UI alike.
  A session keeps the list for a minute; a picker opened after that asks the backend
  again, so a model that has come out since the session started is there.
  `/model <id>` switches directly. The conversation is kept when switching. The picker
  has the effort on a row over the list: `←`/`→` (or `Tab`) change it, and `Enter` takes
  the model at that effort (on the model in use, the effort alone); `Esc` leaves both.
- `/effort`, or `Ctrl+G`, opens an effort picker (↑/↓ or j/k to move, 1–6 to pick, Enter to
  apply, Esc to cancel; the current level is marked with ●, and where the backend doesn't
  take a level as it is for the model in use, the picker says so). The footer shows the
  effort beside the model when it isn't the default. `/effort <level>` sets it directly (`low`,
  `medium`, `high`, `xhigh`, `max`, or `default` to omit it). It is sent as `output_config.effort`; models that don't support it
  (e.g. Haiku 4.5) or a given level reject the request with an error. Shown in the status bar when set.
- `/thinking` toggles adaptive thinking (on by default). `/thinking on` (or `adaptive`)
  and `/thinking off` set it explicitly. Shown in the status bar; changes during a run
  take effect on the next message.
- `/compact [focus]` summarizes the conversation to free context
- `/goal <condition>` keeps the agent working until the condition holds, e.g.
  `/goal cargo test passes with no warnings`. After each turn a separate checker (a
  subagent on the same backend and model) verifies the condition requirement by
  requirement, by reading files and running commands rather than trusting the agent's
  report, and answers `[goal met]` or `[goal not met]`. Its steps show in the transcript
  (marked `↳`), and its tool calls follow your permission mode and rules, with
  `write_file` and `edit_file` always denied. Until it confirms, the agent gets a
  continuation prompt with the checker's findings. Write conditions the checker can
  verify: one measurable end state (a test or build that passes, a file that exists), and
  any constraints that matter ("without changing the public API"). Conditions are limited
  to 4,000 characters; put longer specs in a file and point the goal at it.
  - The goal pauses when the agent ends a turn with `[goal blocked]` (it needs you), on
    interrupts (Esc), after 3 turns in a row without a tool call (it looks stuck), after
    20 turns without success, and when the checker gives no verdict. Failed turns and
    checks are retried after 1, 5 and 15 minutes before the goal pauses.
  - A paused goal continues when you send a message (the message is the next turn, with
    the goal recalled for the agent) or with `/goal resume`. `/goal pause` holds it until
    `/goal resume`, so you can talk about other things in between.
  - `/goal` alone shows the goal, its turns, time, tokens and the checker's last findings.
    `/goal clear` (or `stop`, `off`, `cancel`) drops it; setting a new goal replaces it.
  - The goal is shown above the input (and in the web UI) with its state, turn count and
    time. Messages you type during a goal reach the agent mid-turn, or go along with the
    next continuation when typed while the checker runs. The checker is shown them too,
    and counts their requests as part of the goal.
  - The goal is saved with the session: `/resume` (and `tamale --continue`) brings it back
    paused. `/clear` drops it.
- `/backend` opens a backend picker; `/backend api|claude-code|codex|antigravity|<provider>` (e.g. `deepseek`) switches directly, keeping the conversation
- `/login` signs in to Claude Code, Codex or Antigravity (with their backends; see [Backends](backends.md)). After a sign-in that ran out mid-turn, it asks again what that stopped (see [When a sign-in runs out](backends.md#when-a-sign-in-runs-out))
- `/add-dir [path]` adds a directory to the agent's scope; without a path it opens a file tree
  browser to pick one (in the web UI and the desktop app, a folder picker), and
  `/add-dir list` lists the current scope
- `/rm-dir <path>` takes a directory `/add-dir` added back out of the scope: by its path, as
  it was added or as the list shows it, or by its folder's name when only one has it. The
  working directory stays. `/remove-dir` is the same
- `/chef` goes to the tamale chef, which looks after all your sessions (see [The chef](chef.md)),
  starting it if it's off; `/chef off` stops it wherever it runs. The footer's **Chef** tab says
  **on** or **off**: `Enter` goes to it, and `x` on it stops it
- `/factory` goes to the tamale factory, a board of tickets and the devs that work them (see
  [The factory](factory.md)), starting it if it isn't running. `/dev [dir]` starts a dev
  here, or in `dir`, and goes to it. In a dev with work up for review, `/go` ships it and
  `/nogo <feedback>` sends it back for another round
- `/prs` goes to your pull requests on GitHub, an inbox that only reads (see
  [Pull requests](prs.md)), starting it if it isn't running
- `/resume [n|id]` continues a saved session (see [Sessions](sessions.md#sessions))
- `/undo` and `/rewind` restore files and rewind the conversation (see [Checkpoints](sessions.md#checkpoints-and-undo))
- `/diff [args]` opens the diff viewer (see [Diff viewer](diff-viewer.md))
- `/artifacts` opens the conversation's artifacts (see
  [below](#artifacts-in-the-terminal)); `/artifacts files` lists the ones saved from `/web`
- `/browser [off]` serves tamale to a browser tab (see [Browser](web.md#browser))
- `/web [off]` opens a chat-first web UI with pullspace for the code (see [Web UI](web.md#web-ui)).
  In the page, `/voice` talks to the session through Gemini, `/video [what]` has tamale
  animate something with Manim (narrated with Gemini's voice when there's a Gemini key), and
  `/learn [what]` teaches it from the ground up as a lesson with questions in each part
- `/remote [off]` makes the session reachable through a tamale-hub (see [Remote access](remote-access.md))
- `/permissions [mode]` shows the mode and rules, or sets `read-only`, `ask`, `accept-edits` or `auto`
- `/mcp` opens a picker of the Claude Code login's MCP servers, with whether each connects (from `claude mcp list`): space or enter turns one on or off for tamale's runs and saves it to `backend.mcp.claude` in your `config.toml` (comments kept). In the web UI it's a dialog with a switch on each server
- `/clear` resets the conversation, `/quit` (or `/exit`) quits. In the web UI, `/quit` and the
  ⏻ button in the top bar close the session, after asking

Direct clipboard commands use `pbcopy`/`pbpaste` on macOS, PowerShell on Windows,
or `wl-copy`/`wl-paste`, `xclip`, or `xsel` on Linux (install one of those on Linux).
Your terminal's native copy/paste shortcuts also work without these utilities, including over SSH.

## Artifacts in the terminal

An [artifact](web.md#artifacts) is drawn in the chat where the reply has it, as it opens:
cards, tables, code, diffs, charts, diagrams and the rest in styled text, as it streams in.
Replies to what you type in the terminal are still ordinary ones; ask for an artifact to get
one.

What needs using works in the viewer, a screen of its own. `Ctrl+Y` or `/artifacts` opens it
on the newest artifact, and `[` and `]` go to the others:

- `↑/↓` (`j/k`), `PgUp/PgDn`, `Space`, `Ctrl+U/D`, `g/G` and the wheel scroll
- `Tab` and `Shift+Tab` go from control to control and `Enter` uses one, as a click does. `←/→`
  change a tab, a choice, a slider or a walkthrough's step, and go along a chart to read its
  values
- `Enter` on a field starts typing in it, and what the artifact shows follows. `Enter` again is
  done, and sends an answer or a question in a lesson; `Ctrl+J` is a new line
- A button that sends the agent a message sends it and goes back to the chat. In a lesson you
  stay, and the feedback arrives under the part it's about. A button can't run a `/command`
- `y` copies the artifact's text, and `Esc` or `q` goes back to the chat. What you set, opened
  and wrote is kept for when you come back

A picture or a recording is named rather than shown: `Enter` on it opens it in the system's
viewer. The viewer works the same while you [drive a session on another
machine](remote-access.md), except that files are on that machine.
