# Permissions

The permission mode decides which tool calls wait for your approval:

| Mode | Asks before |
| --- | --- |
| `read-only` | nothing: `write_file`, `edit_file`, `bash`, `worker` and `message_session` are refused |
| `ask` | `write_file`, `edit_file`, `bash` and `worker` |
| `accept-edits` | `bash` and `worker` |
| `auto` (default) | nothing |

The chef's `message_session` asks where `bash` does. So do the [factory](factory.md)'s tools
that make a dev act: `start_dev`, `start_ticket`, `queue_ticket`, `hold_queue`,
`send_verdict` and `message_dev`. In
`read-only` mode a factory can look at its board and devs but not change either. The tools for
[pull requests](prs.md) never ask, since they only read from GitHub; `read-only` mode keeps
the agent from marking or following, which are kept on this machine.

Reading, searching and web tools never ask. In `read-only` mode the agent can look around
and explain or plan a change, but allow rules can't let it edit files or run commands. `Shift+Tab` cycles the modes, the status bar
shows the current one, and `/permissions [mode]` shows the rules or sets the mode.

The approval popup offers **yes**, **yes, and don't ask again this session** for a
suggested rule (e.g. `bash:cargo test*` or `edit_file:src/*`), and **no**, after which
you can type what to tell the model instead. `Esc` denies the call and interrupts the
agent. Keys pressed in the first 300 ms are ignored, so typing can't answer by accident.

Rules in `[permissions]` are `tool` or `tool:glob`. The glob matches the command for
`bash`, the path for file tools (as given and relative to the working directory) and the
URL or query for web tools; `*` also matches `/`.

- **Deny** rules are checked first and apply in every mode, including `auto` and `--yes`.
  For `bash` they match the whole command and each part of a compound command; for file
  tools they also match the file name, so `write_file:.env*` blocks `config/.env.local`.
- **Allow** rules skip the prompt. Every part of a compound command (`&&`, `||`, `;`,
  `|`, `&`, newlines) must be allowed. Commands with substitution (`$(…)`, backticks) or
  file redirection never match an allow rule (`2>&1` and `/dev/null` are fine), and
  paths containing `..` never match one. A bare `bash` rule allows every command.

In `-p` mode nothing can be approved interactively: calls that would prompt are denied
and the model is told why, unless `--yes` is passed.

Rules are a guard against mistakes, not a sandbox: an allowed command like `cargo test`
still runs arbitrary build scripts. A project's `tamale.toml` can ask for more caution (a
stricter mode, more deny rules) but not less: its allow rules and a looser mode are ignored,
and tamale says so when it starts. Put allow rules for a project you trust in your own
config, or a file you pass with `--config`.
