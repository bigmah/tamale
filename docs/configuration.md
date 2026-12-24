# Configuration

## Configuration

Defaults live in [`config/default.toml`](../config/default.toml) and are embedded in the
binary. Override just the fields you need in a personal or project TOML file:

```toml
[backend]
kind = "api" # or "claude-code", "codex" or "antigravity"
claude_path = "claude"
claude_config_dirs = ["~/.claude-work"] # more Claude Code logins for the picker
codex_path = "codex"
codex_homes = ["~/.codex-work"] # more Codex logins for the picker
antigravity_path = "agy"

[backend.mcp]
claude = ["gmail", "slack"] # the Claude Code login's own MCP servers it may use

[model]
name = "claude-opus-5-5"
effort = "high"
thinking = "adaptive"
# context_window = 1000000 # otherwise inferred from the selected model

[agent]
max_tokens = 64000
compact_max_tokens = 8000
auto_compact_percent = 80
max_retries = 5
request_timeout_secs = 300
keep_awake = true # a Mac left alone doesn't go to sleep while the agent works

[ui]
verbose = false
mouse = true
vim = false # vim-style prompt editing; /vim toggles it
prompt_lines = 1 # least height of the prompt box (/prompt changes it)
vim_prompt_lines = 4 # the same in vim mode

[permissions]
mode = "accept-edits"
allow = ["bash:cargo *", "bash:git status*", "bash:git diff*", "mcp:slack/*"]
deny = ["bash:git push*", "bash:rm -rf *", "write_file:.env*", "mcp:gmail/send_*"]
```

Settings are merged field by field, in this order (later values win):

1. Built-in `config/default.toml`
2. `~/.config/tamale/config.toml` (or `$XDG_CONFIG_HOME/tamale/config.toml`)
3. `tamale.toml` in each directory from the enclosing git root down to the working
   directory; outside a repository, only the working directory is checked
4. A file passed with `--config <path>` (relative to the working directory)
5. The `TAMALE_*` environment variables below
6. `--backend`, `--model`, `--effort`, and `--thinking` flags

All fields are optional in override files. `permissions.allow` and `permissions.deny`
lists are combined across layers rather than replaced. `effort = "default"` resets an inherited
effort to the API default. Unknown fields, invalid types, empty model names, zero
token limits and compaction percentages outside 1–100 produce a startup error.
Missing personal/project files are skipped; an explicit `--config` file must exist.

A repository is someone else's code until you've read it, so opening one can't do anything on
its say-so. A project's `tamale.toml` can't set `[hub]` (where this session and your key's auth
value go), `backend.claude_path`, `codex_path`, `antigravity_path`, `claude_config_dirs` or
`codex_homes` (what tamale runs), `backend.mcp` (which of your MCP servers, like your mail or
chat, a CLI may use) or `permissions.allow`, and it can make `permissions.mode` stricter but not looser.
tamale says what it ignored when it starts. All of them work from your own `config.toml` or a
file you pass with `--config`.

The same settings apply to interactive and `-p` runs, tool follow-ups, retries and
manual/automatic compaction. Settings load at startup; slash commands change the
current session's settings without rewriting TOML files.

`TAMALE_BACKEND` sets the backend (`api`, `claude-code`, `codex`, `antigravity` or a provider's name, e.g.
`deepseek`; see [Backends](backends.md#openai-compatible-providers)).
`TAMALE_MODEL` sets the default model (otherwise `claude-opus-5-5`).
`TAMALE_EFFORT` sets the default effort level (otherwise the API default).
`TAMALE_THINKING` sets the thinking mode (`adaptive` or `on`, the default; `off` to disable).
`TAMALE_CONTEXT_WINDOW` overrides the context window size (default: 1M tokens for Claude 5, Opus 4.6+ and Sonnet 4.6; 200k for older models).
API keys (`ANTHROPIC_API_KEY`, each provider's `api_key_env`, `BRAVE_SEARCH_API_KEY`) and storage paths
(`TAMALE_SESSIONS_DIR`, XDG directories) continue to use environment variables.

Adaptive thinking is **on by default**: Claude decides when and how much to reason,
with `--effort` or `/effort` controlling thoroughness. The setting applies to tool
follow-ups and compaction as well as normal replies. Thinking blocks and their
signatures are preserved in conversation history; thinking text is not displayed.
Claude's thinking is bound to the system prompt it was made under. When that changes in a
conversation (a browser or phone starts or stops watching, `/add-dir`, an edited
`AGENTS.md`), the API drops the thinking from before the change and the conversation goes on.
Use `--thinking off` or `/thinking off` for models that don't support adaptive
thinking (e.g. Haiku 4.5). See [Anthropic's thinking documentation](https://platform.claude.com/docs/en/build-with-claude/thinking).

## Project instructions

These files are appended to the system prompt if present (duplicates skipped):

1. `~/.config/tamale/AGENTS.md` (or `$XDG_CONFIG_HOME/tamale/AGENTS.md`)
2. `AGENTS.md` and `CLAUDE.md` in every directory from the git root down to the working directory
3. The same instruction discovery for each additional directory added with `/add-dir`
   or `--add-dir`; project instructions apply within their respective directories

## Additional directories

Use `/add-dir ../shared` to include another directory in the agent's scope, or pass
`--add-dir <path>` at startup (repeat the flag for multiple directories). `/add-dir`
without a path opens a file tree browser at the working directory's parent, with vim keys:
`j`/`k` to move, `l`/`h` (or →/←) to open a directory or go up, `gg`/`G` and
`Ctrl+D`/`Ctrl+U` to jump, `/` to filter (Enter keeps the filter, Esc clears it), `.` to show
hidden directories, `~` for home, `\` for the root, and Enter to add the highlighted one (the
top row is the directory being shown). The list only scrolls when the selection nears its
edge. `/add-dir list` lists the working directory and all added
directories. In the web UI and the desktop app, `/add-dir` alone opens a folder picker
beside the working directory: go into folders, filter them, and **Add this folder to the
scope**.

`/rm-dir <path>` takes an added directory back out: `/rm-dir ../shared`, the path as
`/add-dir list` shows it, or just `shared` when one added directory is called that. The
working directory can't be removed. In the web UI, `/rm-dir ` lists the added directories
to pick from. Like an addition, it takes effect on the next message.

Relative paths resolve from the original working directory. Absolute paths, `~` and
`~/...` work too; paths containing spaces can be entered as-is or enclosed in quotes
in the slash command. Directories must exist; duplicate paths and symlinks to an
already added directory are skipped.

The agent receives the full directory list and project instructions on each turn,
including compaction. It can read, edit, search and run commands in added directories
using their absolute paths. The original working directory stays the base for relative
tool paths and shell commands. Additions during a run take effect on the next message.
`/clear` keeps the directory scope, and the footer shows the number of extra directories.
This defines task context; tools already run without a filesystem sandbox.

## Context, caching and retries

- **Prompt caching** is always on: the system prompt, tool definitions and latest message are
  marked with Anthropic cache breakpoints, so each request mostly reads the conversation from cache.
- The footer shows the **current working directory** above the status bar.
- The status bar shows the **context usage** of the last request against the window
  (yellow at 60%, red at 80%) and session totals with the cache hit rate.
- **Compaction**: `/compact [focus]` replaces the conversation with a model-written summary.
  It also runs automatically before a request once the context reaches
  `agent.auto_compact_percent` (default 80%, also mid-turn).
- **Retries**: rate limits (429), overload (529), 5xx and network errors are retried up to
  `agent.max_retries` times (default 5) with exponential backoff (honoring `Retry-After`).
- **Long tasks** have no fixed tool-step or total-token limit. `agent.max_tokens` is a
  limit for each response, including thinking, rather than the whole task. Responses
  that hit it continue automatically with the conversation preserved. Calls from a
  cut-off response are discarded and the model is asked to reissue them in smaller
  steps. Compaction summaries also continue if they hit their response limit.
- **Stalled requests**: opening a stream or waiting for its next event times out after
  `agent.request_timeout_secs` (default 300 seconds), then uses the same retry policy.
  This is an inactivity timeout; active responses can run longer. Streams that close
  without a final response are also retried. A blank reply gets one continuation
  attempt before an explicit error. Continuations and retries are shown in the chat.
  Normal final replies end the run; press `Esc` to interrupt ongoing work.
- <a id="sleep"></a>**Sleep, and a network that's gone**: a turn outlives the lid being closed. Its connection
  to the model doesn't, and nothing says so when the machine wakes, so tamale watches for
  that: an answer that was due is waited for a little longer (30 seconds with an API key; a
  minute with Claude Code, two with Codex and Antigravity, whose CLIs hold the connection)
  and then asked for again, in the same session, from where it was. While there's no network
  it goes on trying, at most every 30 seconds for up to an hour of being awake, and none of
  that counts against `agent.max_retries`. A command or a worker that was running goes on
  where it was. The same goes for a [factory](factory.md)'s devs and their workers, each of
  which is a session of its own, and what's connected through a hub connects again as soon
  as the machine is awake.
- **Staying awake**: while a turn is running, and isn't waiting for you, a Mac that's left
  alone doesn't go to sleep (`agent.keep_awake`, on by default). Closing the lid is up to
  macOS: on battery it's always sleep, and plugged in it usually is too unless a display is
  connected. The work then waits, and goes on when you open it.

## MCP servers of a Claude Code login

The `claude-code` backend can use MCP servers you've added to its login with `claude mcp add`
(user scope, or local scope for the working directory), such as your mail or chat. List them
by name in `backend.mcp.claude`; each login in the picker uses its own servers of those names.
Claude Code connects to them itself, with the same definitions and the login's own stored
credentials, and tamale never sees those credentials.

tamale still decides every call: Claude Code asks it first, and the call goes through the
permission rules as `mcp:<server>/<tool>` (`mcp` alone is all of them) and the approval prompt.
tamale can't tell which tools only read, so they ask in `ask` and `accept-edits`, run in
`auto`, and run in `read-only` only when an allow rule names them. For read-only servers:

```toml
[backend.mcp]
claude = ["gmail", "slack"]

[permissions]
allow = ["mcp:slack/*", "mcp:gmail/search_*", "mcp:gmail/read_*"]
deny = ["mcp:gmail/send_*"]
```

Only listed servers load: never the repository's `.mcp.json`, Claude Code's other servers or
claude.ai connectors. Their definitions, which may hold keys, go to Claude Code in a file only
you can read, removed when the turn ends. The chef and compaction don't use them.

`/mcp` lists the login's servers and whether each connects, and turns each on or off for tamale:
it saves `backend.mcp.claude` in your own `config.toml`, keeping the rest of the file as you
wrote it, and the next turn uses it. A `--config` file that sets it still wins at the next start.
