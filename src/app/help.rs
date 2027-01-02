use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};

pub(super) const COMMANDS: &[(&str, &str)] = &[
    (
        "/help",
        "Show this help (scroll with ↑/↓, close with Esc or q)",
    ),
    ("/model", "Pick a model from a list (type to filter)"),
    (
        "/add-dir [path]",
        "Add a directory to the agent's scope; omit the path to browse for one, or /add-dir list",
    ),
    (
        "/rm-dir <path>",
        "Take a directory /add-dir added back out of the agent's scope, by its path or its folder's name; alone, lists them",
    ),
    (
        "/model <id>",
        "Switch directly to a model, e.g. /model claude-opus-5-5",
    ),
    (
        "/goal <condition>",
        "Keep working, turn after turn, until a checker confirms the condition holds (/goal shows it; pause, resume, clear)",
    ),
    (
        "/compact [focus]",
        "Summarize the conversation to free up context (optional focus instructions)",
    ),
    (
        "/effort",
        "Pick an effort level from a list (↑/↓ to choose); Ctrl+G opens it too",
    ),
    (
        "/effort <level>",
        "Set effort directly: low, medium, high, xhigh, max, or default",
    ),
    (
        "/thinking [mode]",
        "Toggle adaptive thinking (on by default); /thinking on|off to set",
    ),
    (
        "/verbose [on|off]",
        "Toggle verbose output (full tool calls and their output; off by default)",
    ),
    (
        "/mouse [on|off]",
        "Toggle mouse wheel scrolling (on by default; hold Shift/Option to select text)",
    ),
    (
        "/prompt [lines|+|-|reset]",
        "Set the prompt box's least height in lines (separately for vim mode, where it's 4 by default); Ctrl+T toggles half the screen",
    ),
    (
        "/vim [on|off]",
        "Toggle vim-style editing in the prompt (off by default; vim = true under [ui] keeps it on)",
    ),
    (
        "/copy [all]",
        "Copy the latest reply, or all user/assistant messages, to the clipboard",
    ),
    (
        "/paste",
        "Insert clipboard text into the prompt without sending",
    ),
    (
        "/resume [n|id]",
        "Pick a saved session from this directory to continue (or resume the nth / by id)",
    ),
    (
        "/undo",
        "Restore files the last turn changed and remove it from the conversation",
    ),
    (
        "/rewind",
        "Pick a turn to return to; restores files from it and every later turn",
    ),
    (
        "/diff [args]",
        "Open the Diff tab: uncommitted changes, or /diff commits, /diff commit <rev>, /diff branches [base [head]]; other args go to git diff, e.g. /diff main",
    ),
    (
        "/permissions [mode]",
        "Show the permission mode and rules, or set read-only, ask, accept-edits or auto",
    ),
    (
        "/mcp",
        "Pick which of the Claude Code login's MCP servers tamale's runs use (saved to backend.mcp.claude in your config.toml), and see whether each connects",
    ),
    (
        "/backend [kind]",
        "Pick where inference comes from, incl. providers with a key and each Claude Code, Codex or Antigravity login (or /backend api|claude-code|codex|antigravity|deepseek|…)",
    ),
    (
        "/login",
        "Sign in to Claude Code, Codex or Antigravity (their backends; the footer shows where inference comes from)",
    ),
    (
        "/browser [off]",
        "Use tamale from a browser tab too (keys in either switch to it); /browser off stops it",
    ),
    (
        "/web [local|off]",
        "Open a chat-first web UI on your Wi-Fi with pullspace for the code (/review there); /web local keeps it to this machine, /web off stops it (ctrl+o or the Web tab opens it too)",
    ),
    (
        "/remote [off|<key>]",
        "Make the session reachable anywhere through tamale-hub.com (set TAMALE_HUB_KEY to a key made on the site, or give it as /remote thk_… to use it for this run; encrypted so the hub can't read it); esc on its screen goes back to the TUI and stays connected, /remote shows the screen again, /remote off or x there disconnects (the Remote tab shows on/off and does the same as /remote)",
    ),
    (
        "/artifacts [files]",
        "Open the conversation's artifacts on a screen of their own, where their tabs, forms, buttons and lessons work (Ctrl+Y does too); /artifacts files lists the saved ones (in /web: browse every session's)",
    ),
    ("/clear", "Clear the conversation and start fresh"),
    (
        "/sessions",
        "See the other sessions on this machine, to join or stop, and on other machines through the hub, to drive from here (the Sessions tab opens it too)",
    ),
    (
        "/chef [on|off]",
        "Talk to the tamale chef, an agent that looks after every session on your hub key: what each is doing, side questions they answer without it touching their conversation, and messages into them (the Chef tab and `tamale chef` do the same); /chef off stops it wherever it runs (it stays saved), as x on the Chef tab and `tamale chef off` do. The Chef tab shows on/off",
    ),
    (
        "/factory",
        "Go to the tamale factory, starting it if it isn't running: a board of tickets, and devs that work them (`tamale factory` does the same). Ask it to write tickets, take on devs and start work; its board is in /web",
    ),
    (
        "/prs",
        "Go to your pull requests, opening them if they aren't (`tamale prs` does the same): an inbox of the ones on GitHub that tag you, want your review or are yours, and of every new one in a repository you follow. Open one in /web to read its change and ask its reviewer. It reads through the gh CLI and never writes to GitHub",
    ),
    (
        "/dev [dir]",
        "Start a dev here, or in dir, and go to it (`tamale dev` does the same): a session that takes a ticket, has a worker do it in a git worktree, puts the result up for review, and ships it on your go",
    ),
    (
        "/go, /nogo <feedback>",
        "In a dev with work up for review: /go ships it by the ticket's ship plan; /nogo sends it back for a fresh worker with your feedback",
    ),
    (
        "/detach",
        "Leave this session running in the background (tamale attach comes back)",
    ),
    ("/quit, /exit", "Quit tamale"),
];

const KEYS: &[(&str, &[(&str, &str)])] = &[
    (
        "Prompt",
        &[
            (
                "Enter",
                "Send message (while the agent runs: queue it for the next step)",
            ),
            ("Alt+Enter / Shift+Enter", "Insert newline"),
            (
                "↑ / ↓",
                "Move between lines; at the top/bottom, recall earlier prompts",
            ),
            ("Ctrl+J", "Insert newline"),
            (
                "Tab, → (after a /)",
                "Fill in the command shown in grey; ↑/↓ pick another, Enter runs it, Esc hides the list",
            ),
            ("←/→, Home/End", "Move cursor"),
            ("Ctrl+A / Ctrl+E", "Start / end of line"),
            ("Ctrl+U", "Delete to start of line"),
            (
                "Ctrl+T",
                "Make the prompt box taller (half the screen), or back",
            ),
            ("Ctrl+W, Alt+Backspace", "Delete previous word"),
            ("Backspace / Delete", "Delete character"),
            (
                "Ctrl+V / Shift+Insert",
                "Paste clipboard text without sending",
            ),
            (
                "Terminal paste (Cmd+V)",
                "Pastes text; big pastes show collapsed",
            ),
        ],
    ),
    (
        "Vim mode (/vim)",
        &[
            (
                "Enter (Insert)",
                "New line, indented like this one (a /command still runs)",
            ),
            ("Tab (Insert)", "Indent by four spaces"),
            ("Esc", "Normal mode (Esc again interrupts the agent)"),
            ("Enter (Normal), :w", "Send the prompt"),
            ("i a I A o O", "Back to Insert mode"),
            ("h j k l, w b e, W B E", "Move"),
            ("{ }, ip ap", "Paragraphs: move, or as text objects"),
            (">> <<, > < + motion", "Indent / outdent lines"),
            (
                "gqq, gq + motion, gqip",
                "Rewrap to 80 columns (lists and code blocks kept)",
            ),
            (".", "Make the last change again"),
            (
                ":N, :s/a/b/g, :%s/a/b/gi, :q",
                "Go to line N, substitute (regex) on this or every line, clear",
            ),
            (
                "0 ^ $, gg G, f t F T ; , %",
                "Move along the line and the prompt",
            ),
            (
                "d c y + motion, dd cc yy",
                "Delete, change, yank (with counts: 2dw, 3dd)",
            ),
            (
                "iw aw i\" a\" i( a( i[ i{ …",
                "Text objects for d, c, y and Visual mode",
            ),
            ("x X D C s S Y r J ~", "Quick edits"),
            ("p P", "Put what was deleted or yanked"),
            ("u / Ctrl+R", "Undo / redo"),
            (
                "v / V",
                "Select characters / lines, then d, c, y, p, ~, u, U",
            ),
        ],
    ),
    (
        "Conversation",
        &[
            ("PgUp / PgDn", "Scroll chat by 10 lines"),
            ("Shift+↑ / Shift+↓", "Scroll chat by 1 line"),
            (
                "Mouse wheel",
                "Scroll chat by 3 lines (also scrolls help and pickers)",
            ),
            (
                "↓ (below the prompt)",
                "Focus the tabs: ←/→ pick Sessions (like /sessions), Remote (like /remote), Web (like /web), Diff or Chef, Enter opens it (x on Chef stops the chef when it's on); ↑ or Esc back",
            ),
            (
                "↓ (below the tabs)",
                "Focus the backend and model: ←/→ pick one, Enter opens its picker (like /backend, /model); ↑ back",
            ),
            (
                "Ctrl+O / click Web",
                "Open the web UI on your Wi-Fi, like /web",
            ),
            (
                "Click Remote",
                "Connect to the hub or show its QR code, like /remote",
            ),
            (
                "Click Sessions",
                "See and join other sessions, like /sessions",
            ),
            (
                "1 / 2 / 3 (in a diff)",
                "Compare the working tree, one commit (J/K step to the older and newer one) or two branches; b and c pick which, s swaps the branches",
            ),
            (
                "v / V (in a diff)",
                "Select lines; Enter quotes them into the prompt, y copies",
            ),
            (
                "Esc",
                "Interrupt the agent (unsent queued messages return to the input)",
            ),
            (
                "Shift+Tab",
                "Cycle permission mode: ask → accept-edits → auto → read-only",
            ),
            ("Ctrl+G", "Open the effort picker (as /effort does)"),
            ("Ctrl+Y", "Open the newest artifact (as /artifacts does)"),
            (
                "Ctrl+C",
                "Detach, leaving the agent running / clear input / quit",
            ),
            ("Ctrl+D", "Quit (when input is empty)"),
            (
                "Select + terminal copy (Cmd+C)",
                "Hold Shift/Option while dragging to select, then copy normally",
            ),
            ("Ctrl+Shift+C", "Copy the latest assistant reply"),
        ],
    ),
    (
        "Artifact (/artifacts)",
        &[
            (
                "↑/↓ or j/k, PgUp/PgDn",
                "Scroll (g/G for the top and bottom)",
            ),
            (
                "Tab / Shift+Tab",
                "Go to the next or previous control; Enter uses it, or starts typing in a field",
            ),
            (
                "←/→",
                "Change a tab, a choice, a slider or a step, or read a chart's values",
            ),
            ("Click", "Use a control"),
            ("[ / ]", "Go to the artifact before or after"),
            ("y", "Copy its text"),
            ("Esc / q", "Back to the chat; it keeps its place"),
        ],
    ),
    (
        "Model picker",
        &[
            ("Type", "Filter models by id or name"),
            ("↑/↓, Ctrl+P/Ctrl+N", "Move selection"),
            ("←/→, Tab", "Change the effort that goes with the model"),
            ("Enter", "Switch to selected model, at the effort picked"),
            ("Esc", "Cancel"),
        ],
    ),
    (
        "Sessions picker",
        &[
            ("↑/↓, j/k", "Move selection"),
            ("Enter", "Join the session; this one keeps running"),
            (
                "x",
                "Stop the session (twice if it's mid-turn); it stays saved",
            ),
            ("Esc", "Close"),
        ],
    ),
    (
        "Resume picker",
        &[
            ("Type", "Filter sessions by title"),
            ("↑/↓, Ctrl+P/Ctrl+N", "Move selection"),
            ("Enter", "Resume selected session"),
            ("Esc", "Cancel"),
        ],
    ),
    (
        "Approval prompt",
        &[
            ("y / Enter on Yes", "Run the tool call"),
            ("a", "Run it and allow the shown rule for this session"),
            (
                "n",
                "Deny it, then type what to tell the model (Enter sends)",
            ),
            ("Esc", "Deny and interrupt the agent"),
        ],
    ),
    (
        "Agent questions",
        &[
            ("↑/↓, j/k", "Move between options"),
            (
                "Enter / 1–9",
                "Pick an option (or confirm a multiple choice)",
            ),
            ("Space", "Toggle an option of a multiple choice"),
            (
                "Last option",
                "Type your own answer (Enter confirms, Esc back)",
            ),
            ("←/→, Tab", "Go between questions and the Submit page"),
            ("Esc", "Interrupt the agent"),
        ],
    ),
    (
        "Add-dir browser",
        &[
            ("j/k, ↑/↓", "Move selection"),
            ("l/→/Tab, h/←/-", "Open the directory, or go up"),
            ("gg/G, Ctrl+D/U, Ctrl+F/B", "Top/bottom, half page, page"),
            ("/", "Filter (Enter keeps it, Esc clears it)"),
            (".", "Show or hide hidden directories"),
            ("~ / \\", "Go home / to the root"),
            ("Enter", "Add the highlighted directory"),
            ("Esc / q", "Clear the filter, or cancel"),
        ],
    ),
    (
        "Rewind picker",
        &[
            ("↑/↓, j/k", "Move selection (most recent turn first)"),
            ("Enter", "Rewind to before the selected turn"),
            ("Esc / q", "Cancel"),
        ],
    ),
    (
        "Effort picker",
        &[
            ("↑/↓, j/k, Ctrl+P/Ctrl+N", "Move selection"),
            ("1–6", "Pick a level"),
            ("Enter", "Apply selected level"),
            ("Esc / q", "Cancel"),
        ],
    ),
    (
        "Help",
        &[
            ("↑/↓ or j/k", "Scroll by 1 line"),
            ("PgUp / PgDn, Space", "Scroll by a page"),
            ("Home/End or g/G", "Jump to top / bottom"),
            ("Esc / q", "Close help"),
        ],
    ),
];

const TOOLS: &[(&str, &str)] = &[
    ("read_file", "Read a file"),
    ("list_dir", "List a directory"),
    ("write_file", "Create/overwrite a file"),
    ("edit_file", "Replace exact text in a file"),
    ("grep", "Search file contents (regex or literal)"),
    ("glob", "Find files by glob pattern"),
    ("web_search", "Search the web (DuckDuckGo or Brave)"),
    ("web_fetch", "Read a web page as text"),
    ("bash", "Run a shell command"),
];

pub(super) fn help_lines() -> Vec<Line<'static>> {
    fn heading(lines: &mut Vec<Line<'static>>, title: &'static str) {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(title.bold().fg(Color::Magenta)));
    }
    fn rows(lines: &mut Vec<Line<'static>>, items: &[(&'static str, &'static str)], color: Color) {
        let width = items
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(0);
        for (key, desc) in items {
            lines.push(Line::from(vec![
                Span::from(format!("  {key:<width$}  ")).fg(color),
                Span::from(*desc),
            ]));
        }
    }

    let mut lines = Vec::new();
    heading(&mut lines, "Commands");
    rows(&mut lines, COMMANDS, Color::Cyan);
    for (section, items) in KEYS {
        heading(&mut lines, section);
        rows(&mut lines, items, Color::Yellow);
    }
    heading(&mut lines, "Tools the agent can use");
    rows(&mut lines, TOOLS, Color::Green);
    heading(&mut lines, "Options");
    rows(
        &mut lines,
        &[
            (
                "--add-dir <path>",
                "Include another directory in the agent's scope (repeatable)",
            ),
            (
                "--config <path>",
                "Additional TOML settings (after user and project files)",
            ),
            (
                "--model <id>",
                "Anthropic model to use (or set TAMALE_MODEL)",
            ),
            (
                "--effort <level>",
                "Effort level: low|medium|high|xhigh|max (or set TAMALE_EFFORT)",
            ),
            (
                "--thinking <mode>",
                "Thinking: adaptive|off (default: adaptive; or set TAMALE_THINKING)",
            ),
            (
                "-c, --continue",
                "Go back to the most recent session in this directory, running or saved",
            ),
            (
                "--foreground",
                "Run the session in this terminal's process, so it can't detach",
            ),
            ("-r, --resume", "Pick a saved session to resume on startup"),
            ("-p <prompt>", "Run one prompt non-interactively and exit"),
            (
                "-y, --yes",
                "With -p, run calls that would need approval (deny rules still apply)",
            ),
        ],
        Color::Cyan,
    );
    lines
}
