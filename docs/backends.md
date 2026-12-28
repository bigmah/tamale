# Backends

The backend decides where inference comes from; everything else is the same. Tools,
permission prompts, checkpoints and `/undo`, sessions, compaction and usage totals work
identically, and the footer's bottom row shows the backend and model
(`backend Claude Code · Max ▾  model claude-opus-4-8 ▾`); `↓` twice from the prompt, or a
click, picks another.

| Backend | Selected with | Authenticates with |
| --- | --- | --- |
| `api` (default) | `kind = "api"`, `--backend api`, `TAMALE_BACKEND` | `ANTHROPIC_API_KEY` |
| `claude-code` | `kind = "claude-code"`, `--backend claude-code`, `TAMALE_BACKEND` | The Claude Code CLI's sign-in (Claude subscription or Console account) |
| `codex` | `kind = "codex"`, `--backend codex`, `TAMALE_BACKEND` | The Codex CLI's sign-in (ChatGPT plan or OpenAI API key) |
| `antigravity` | `kind = "antigravity"`, `--backend antigravity`, `TAMALE_BACKEND` | The Antigravity CLI's sign-in (Google account) |
| a provider, e.g. `deepseek` | `kind = "deepseek"`, `--backend deepseek`, `TAMALE_BACKEND` | The provider's API key, e.g. `DEEPSEEK_API_KEY` (see [below](#openai-compatible-providers)) |

`/backend` opens a picker to switch mid-session (↑/↓ or j/k to move, 1–9 to jump, Enter to
switch, Esc to cancel; the current backend is marked with ●). `/backend api`,
`/backend claude-code`, `/backend codex` and `/backend antigravity` (your default login of
each CLI) switch directly. Codex logins work like Claude Code logins below (see
[Codex](#codex)); Antigravity has a single login (see [Antigravity](#antigravity)).

The picker also has an **Update Claude Code** and an **Update Codex** row for each of the
two that's installed (the web UI's picker too). Picking one runs the CLI's own `update`
(`claude update`, `codex update`), which goes through whatever installed it (npm,
Homebrew or its own installer), and says the version before and after. The picker stays
open while it runs. A CLI's service offers only the models its installed release knows,
so updating is how its newest models get into `/model`.

If the `api` backend is selected and `ANTHROPIC_API_KEY` isn't set, tamale opens with this
picker so you can choose (`-p` runs exit with an error instead); in the web UI and the
desktop app, a card above the prompt lists the backends to pick from (see [the backend
picker](web.md)). What's asked before one is chosen isn't lost: it goes out once there's a
backend, signed in. To skip the question next time, set `kind` in
`~/.config/tamale/config.toml` or `TAMALE_BACKEND`. Sessions started from one that has a
backend (`/dev`, and the devs a [factory](factory.md) starts) use the same one.

**Several Claude Code logins.** Each signed-in Claude Code account is its own row in the
picker, e.g. `Claude Code · Max · me@home.dev` and `Claude Code · Team · me@work.dev`.
With more than one, the footer names the account too. The picker lists:

- your default login (Claude Code's default, or `CLAUDE_CONFIG_DIR` if tamale was started
  with it),
- `~/.claude`, when that isn't the default and is signed in,
- config directories listed in `backend.claude_config_dirs` that are signed in,
- accounts added with **Sign in to another Claude Code account…**: tamale creates a config
  directory under `~/.local/share/tamale/claude-code/` (`$XDG_DATA_HOME`), runs
  `claude auth login` for it and switches to it. Signing in to an account that's already
  listed switches to that one instead. `d` (or Delete) removes an added account: it
  signs it out and deletes its directory. The current backend can't be removed.

Claude Code keeps each login in its own config directory, so tamale runs each one with
its `CLAUDE_CONFIG_DIR`; sessions and settings of different logins stay separate.
The conversation carries over in both directions: Claude Code turns are recorded in the
same history the API backend uses, and a switch to Claude Code replays the conversation
to a new Claude Code session. Switching to Claude Code while signed out starts the sign-in;
switching to the API needs `ANTHROPIC_API_KEY`. Resumed sessions keep the current backend.

The `claude-code` backend runs `claude -p` headlessly for each turn, so it needs the
[Claude Code CLI](https://docs.claude.com/en/docs/claude-code) installed (set
`backend.claude_path` if `claude` isn't on `PATH`).

- **Signing in**: at startup tamale checks `claude auth status`. If you're signed out, it
  runs `claude auth login` in the terminal before opening the TUI (`-p` runs exit with
  instructions instead). `/login` signs in again or switches accounts from inside the TUI.
  `ANTHROPIC_API_KEY` is removed from Claude Code's environment so the sign-in is used;
  use the `api` backend for API keys. A login that expires while a session is running
  doesn't lose what you asked: see [When a sign-in runs out](#when-a-sign-in-runs-out).
- **Tools**: Claude Code's built-in tools, settings files, hooks, skills, plugins' MCP
  servers and CLAUDE.md loading are turned off. tamale passes its own system prompt and
  serves its own tools to Claude Code over a local MCP server (127.0.0.1, one per turn,
  with a random token it's given in its environment). Every call therefore goes through tamale's permission rules,
  approval popup and checkpoints.
  The login's own MCP servers named in `backend.mcp.claude` are the exception: Claude Code
  connects to them with the login's credentials, but asks tamale before every call
  (`--permission-prompt-tool`), so the permission rules (`mcp:<server>/<tool>`) and approval
  popup still decide. See [configuration](configuration.md#mcp-servers-of-a-claude-code-login).
- **Conversations**: each tamale session keeps a Claude Code session and continues it
  with `--resume`. After `/undo`, `/rewind`, `/resume`, `/clear`, compaction or a backend
  switch a fresh
  Claude Code session starts, and the earlier conversation is replayed to it as a
  transcript (long tool results shortened). These sessions also appear in Claude Code's
  own `/resume` list.
- **Settings**: `--model`/`/model`, `--effort`/`/effort` and `agent.max_tokens` are passed
  through; `/thinking off` sets `MAX_THINKING_TOKENS=0`. Claude Code handles its own
  retries and in-run context management; tamale still auto-compacts between turns.
  Claude Code has no model listing, so while `ANTHROPIC_API_KEY` is set the model picker
  shows the API's (`/v1/models`); otherwise it shows the built-in list.

### When a sign-in runs out

A CLI's login can expire, or be signed out somewhere else, while a session that uses it
is still running. tamale tells that apart from other errors, for Claude Code, Codex and
Antigravity alike:

- **What you see.** One line saying the sign-in has expired (or isn't there) and what
  happens next, rather than the CLI's own error or a reply that isn't one. What you asked
  isn't lost: it's kept to ask again, and messages you had queued go back to the prompt.
- **In a terminal**, the sign-in starts by itself once the turn has ended, as `/login`
  would. When it's done, tamale asks again what the sign-in stopped. If the turn had
  already done some work, it's asked to carry on from there instead.
- **In the web UI**, a card above the prompt says so. For Claude Code, **Sign in** has
  tamale run `claude auth login` on the session's machine, which opens a browser there;
  finish in it and the session carries on. Not at that machine? The card has a link that
  opens the sign-in page where you are, and takes the code it gives you. **I've signed
  in** is for when you signed in some other way (in a terminal on that machine): tamale
  checks, and carries on. Codex's and Antigravity's sign-ins take a terminal, so their
  card says to attach to the session (`tamale attach`) and run `/login`.
- **A [dev](factory.md)** in the middle of a ticket waits rather than failing it, and
  checks every 45 seconds. Once the login is back, however you made it, the dev goes on
  by itself. Any session waiting like this says **Needs sign-in** on its row in a list of
  sessions.
- **Before it happens.** Claude Code says when a login expires. With less than three days
  left, tamale says so once per session, at startup or after a turn: `/login` makes a new
  one, and until then nothing changes.
- **Goals** (`/goal`) pause rather than retry while the sign-in is missing.

## Codex

The `codex` backend runs `codex exec --json` headlessly for each turn, so it needs the
[Codex CLI](https://github.com/openai/codex) installed (set `backend.codex_path` if
`codex` isn't on `PATH`). It works like the `claude-code` backend:

- **Signing in**: tamale checks `codex login status` and runs `codex login` when you're
  signed out (at startup, on `/login`, or when switching to it). Each Codex login lives in
  its own `CODEX_HOME`; the picker lists your default login, `~/.codex`, the homes in
  `backend.codex_homes`, and accounts added with **Sign in to another Codex account…**
  (kept under `~/.local/share/tamale/codex/`). The footer shows the plan, e.g.
  `via Codex · Plus`.
- **Tools**: Codex runs with `--ignore-user-config` and `--ignore-rules`, a read-only
  sandbox, no AGENTS.md, skills, web search, shell or other built-in tools it allows
  turning off, and tamale's system prompt in place of Codex's instructions. tamale's
  tools are served over the same local MCP server, pre-approved on Codex's side, so
  every call goes through tamale's own permission rules, approval popup and checkpoints.
  Codex's own subagents are turned off through a patched copy of its model catalog
  (`model_catalog_json`, written to the temp directory), so models use tamale's `agent`
  tool instead. Codex's `apply_patch` remains listed, blocked by the read-only sandbox.
- **Conversations**: each tamale session keeps a Codex thread and continues it with
  `codex exec resume`; after anything that rewrites the history a new thread starts with
  the conversation replayed, as with Claude Code.
- **Models**: `/model` lists Codex's model catalog (`codex debug models`). While
  `model.name` is a Claude model (the default), Codex uses its own default model and the
  footer says `codex default`. `--effort`/`/effort` sets `model_reasoning_effort`;
  `/thinking` and `agent.max_tokens` don't apply.

  The catalog is the one Codex's service gives the `codex` that's installed, and each
  model in it names the oldest Codex that may use it, so **a model that's missing from
  the list usually means Codex needs bringing up to date** on that machine
  (**Update Codex** in the `/backend` picker, or `codex update`; `codex --version` says
  what's there). A session that's already running
  lists the new models the next time its picker is opened.
- **Context and usage**: Codex reports usage per turn; tamale reads the last request's
  size from Codex's session file for the context meter. Codex compacts its own thread,
  so tamale doesn't auto-compact before Codex turns (`/compact` still works). Costs
  aren't estimated for OpenAI models.

## Antigravity

The `antigravity` backend runs Google's
[Antigravity CLI](https://antigravity.google/docs/cli/headless) (`agy`) headlessly for each
turn, with `--input-format stream-json --output-format stream-json`. Install `agy` (set
`backend.antigravity_path` if it isn't on `PATH`). It works like the other CLI backends:

- **Signing in**: tamale checks the sign-in through `agy acp` (which, unlike `agy -p`,
  doesn't start a browser sign-in when signed out) and runs `agy acp --login` when you're
  signed out (at startup, on `/login`, or when switching to it). Antigravity keeps one login
  in the system keychain, so the picker has one Antigravity row and no "add account" row;
  `/login` switches its account. Sign out with `/logout` inside `agy`.
- **Tools**: for each run tamale writes a custom agent and an MCP config to a private
  temporary directory (removed afterwards) and passes it with `--add-dir`, so nothing is
  written to your repository or Antigravity's settings. The agent's body is tamale's system
  prompt, replacing Antigravity's, and its tool list is empty, so the model has none of
  Antigravity's tools (shell, file edits, browser, subagents, …), only tamale's, served over
  the same local MCP server. Calls to them are allowed in Antigravity for the run only
  (`--settings`), so every call goes through tamale's permission rules, approval popup and
  checkpoints. The MCP config holds the server's token, as Antigravity doesn't expand
  environment variables there; the file is readable only by you. Slash commands are off,
  so a prompt starting with `/` is a message.
- **Conversations**: each tamale session keeps an Antigravity conversation and continues it
  with `--conversation`; after anything that rewrites the history a new one starts with the
  conversation replayed, as with Claude Code.
- **Models**: `/model` lists `agy models`. tamale passes `model.name` when Antigravity knows
  it: a slug like `gemini-3.8-flash-high`, or one without the effort, `gemini-3.8-flash`.
  Claude models have to be one of Antigravity's slugs (`claude-opus-5-5-high`), so while
  `model.name` is tamale's default Claude model, tamale runs `gemini-4-neon` (Antigravity
  picks its own default if it doesn't offer Neon, and the footer says `antigravity default`).
  `--effort`/`/effort` is passed as `--effort`, lowered to
  the closest level the model has, and left out for slugs that name their own effort.
  `/thinking` and `agent.max_tokens` don't apply.
- **Context and usage**: Antigravity reports the usage of each request, so the context meter
  and totals work as on the API; tamale auto-compacts between turns as with Claude Code.
  Usage of Antigravity's own side requests counts in the totals only. Costs aren't estimated.
- **Not turned off**: Antigravity still adds a workspace's `AGENTS.md`/`GEMINI.md` and its
  own rules to the prompt, which tamale's prompt may already include.

## OpenAI-compatible providers

Most providers serve OpenAI's **Chat Completions** API (`POST {base_url}/chat/completions`),
so one backend covers them all. They run through the same agent loop as the Anthropic API.
These are built in, keyed by the environment variable shown:

| Name | Provider | Key | Default model |
| --- | --- | --- | --- |
| `deepseek` | DeepSeek | `DEEPSEEK_API_KEY` | `deepseek-chat` |
| `kimi` | Kimi (Moonshot) | `MOONSHOT_API_KEY` | `kimi-k2.5` |
| `gemini` | Gemini | `GEMINI_API_KEY` | `gemini-4-neon` |
| `openrouter` | OpenRouter | `OPENROUTER_API_KEY` | `moonshotai/kimi-k2` |
| `xai` | xAI | `XAI_API_KEY` | `grok-4` |
| `groq` | Groq | `GROQ_API_KEY` | `openai/gpt-oss-120b` |
| `mistral` | Mistral | `MISTRAL_API_KEY` | `mistral-large-latest` |
| `zai` | Z.ai (GLM) | `ZAI_API_KEY` | `glm-4.6` |
| `openai` | OpenAI API | `OPENAI_API_KEY` | `gpt-5` |
| `ollama` | Ollama on localhost | none | `qwen3-coder` |

Select one with `--backend kimi`, `TAMALE_BACKEND=kimi`, `kind = "kimi"` or `/backend kimi`.
The `/backend` picker lists every provider whose key is set, plus keyless ones like
`ollama`. If the configured provider's key is missing, tamale opens the picker instead
(`-p` runs exit with an error).

- **Models**: while `model.name` is a Claude model, a provider uses its default model, and
  switching to a provider switches to its default (switching back to an Anthropic backend
  returns to the default Claude model). `/model` lists the provider's models from its
  `/models` endpoint; `--model` or `TAMALE_MODEL` pick one at startup.
- **Settings**: `--effort`/`/effort` is sent as `reasoning_effort` (`xhigh` and `max` as
  `high`), and only when set, since not every provider accepts it. `/thinking` doesn't apply.
  `max_tokens` on a provider caps `agent.max_tokens` for APIs with a lower output limit.
- **Context and cost**: context windows are known for the default models' families;
  set `model.context_window` for others (unknown models assume 200k). Costs aren't
  estimated.
- **Switching**: the conversation carries over in both directions. Reasoning from other
  providers is dropped when replaying to the Anthropic API, which only accepts its own.

Override any field of a built-in provider, or add your own, in
`~/.config/tamale/config.toml`:

```toml
[backend.providers.deepseek]
model = "deepseek-reasoner"
max_tokens = 32768

[backend.providers.together]
label = "Together"
base_url = "https://api.together.xyz/v1"
api_key_env = "TOGETHER_API_KEY"
model = "moonshotai/Kimi-K2-Instruct-0905"

[backend.providers.vllm]
base_url = "http://localhost:8000/v1"
api_key_env = ""                   # no key
model = "Qwen/Qwen3-Coder-30B-A3B-Instruct"
```

A project's `tamale.toml` can't set `backend.providers`: a repository must not be able to
send your API keys somewhere else.
