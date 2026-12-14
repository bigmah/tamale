use super::*;
use crate::backend;

fn parse(args: &[&str]) -> Result<Cli> {
    Cli::parse(args.iter().map(|s| s.to_string()))
}

#[test]
fn parses_startup_options_and_keeps_last_value() {
    let cli = parse(&[
        "--config",
        "settings.toml",
        "-m",
        "first",
        "--model",
        "last",
        "-e",
        "HIGH",
        "--thinking",
        "off",
        "-c",
        "-r",
        "-p",
        "a prompt",
    ])
    .unwrap();
    assert_eq!(cli.config, Some(PathBuf::from("settings.toml")));
    assert_eq!(cli.print_prompt.as_deref(), Some("a prompt"));
    assert_eq!(cli.resume, Some(Resume::Pick));
    let mut settings = Settings::default();
    cli.apply(&mut settings).unwrap();
    assert_eq!(settings.model.name, "last");
    assert_eq!(settings.model.effort, Some(Effort::High));
    assert_eq!(settings.model.thinking, Thinking::Off);
}

#[test]
fn omitted_flags_preserve_settings_and_default_resets_effort() {
    let mut settings = Settings::default();
    settings.model.name = "configured-model".into();
    settings.model.effort = Some(Effort::High);
    settings.model.thinking = Thinking::Off;
    parse(&[]).unwrap().apply(&mut settings).unwrap();
    assert_eq!(settings.model.name, "configured-model");
    assert_eq!(settings.model.effort, Some(Effort::High));
    assert_eq!(settings.model.thinking, Thinking::Off);
    parse(&["--effort", "default"])
        .unwrap()
        .apply(&mut settings)
        .unwrap();
    assert_eq!(settings.model.effort, None);
}

#[test]
fn reports_missing_values_unknown_options_and_invalid_modes() {
    for flag in [
        "--add-dir",
        "--config",
        "--model",
        "--effort",
        "--thinking",
        "--print",
    ] {
        assert!(parse(&[flag]).unwrap_err().to_string().contains("needs"));
    }
    assert!(parse(&["--unknown"]).is_err());
    assert!(parse(&["--effort", "typo"]).is_err());
    assert!(parse(&["--thinking", "typo"]).is_err());
    assert!(parse(&["--help"]).unwrap().help);
}

#[test]
fn additional_directories_are_repeatable_and_work_with_print_and_resume() {
    let cli = parse(&[
        "--add-dir",
        "../shared",
        "--add-dir",
        "/tmp/path with spaces",
        "-c",
        "-p",
        "check both",
    ])
    .unwrap();
    assert_eq!(
        cli.additional_dirs,
        [
            PathBuf::from("../shared"),
            PathBuf::from("/tmp/path with spaces")
        ]
    );
    assert_eq!(cli.resume, Some(Resume::Latest));
    assert_eq!(cli.print_prompt.as_deref(), Some("check both"));
    assert!(!cli.yes);
    assert!(parse(&["-p", "go", "--yes"]).unwrap().yes);
    assert!(parse(&["-y"]).unwrap().yes);
}

#[test]
fn backend_flag_selects_where_inference_comes_from() {
    let mut settings = Settings::default();
    parse(&["--backend", "claude-code"])
        .unwrap()
        .apply(&mut settings)
        .unwrap();
    assert_eq!(settings.backend.kind, backend::Kind::ClaudeCode);
    parse(&["-b", "codex"])
        .unwrap()
        .apply(&mut settings)
        .unwrap();
    assert_eq!(settings.backend.kind, backend::Kind::Codex);
    parse(&["-b", "api"]).unwrap().apply(&mut settings).unwrap();
    assert_eq!(settings.backend.kind, backend::Kind::Api);
    parse(&[]).unwrap().apply(&mut settings).unwrap();
    assert_eq!(settings.backend.kind, backend::Kind::Api);
    parse(&["-b", "DeepSeek"])
        .unwrap()
        .apply(&mut settings)
        .unwrap();
    assert_eq!(settings.backend.kind, backend::Kind::Compat);
    assert_eq!(settings.backend.provider, "deepseek");
    assert!(parse(&["--backend"]).is_err());
    let error = parse(&["--backend", "gpt"])
        .unwrap()
        .apply(&mut settings)
        .unwrap_err();
    assert!(format!("{error:#}").contains("kimi"), "{error:#}");
}

#[test]
fn parses_background_subcommands() {
    assert_eq!(
        parse(&["ls"]).unwrap().command,
        Some(Command::List { json: false })
    );
    assert_eq!(
        parse(&["ls", "--json"]).unwrap().command,
        Some(Command::List { json: true })
    );
    assert_eq!(
        parse(&["web", "7"]).unwrap().command,
        Some(Command::Web(Web::Session(7)))
    );
    assert_eq!(
        parse(&["web", "new"]).unwrap().command,
        Some(Command::Web(Web::New { remote: false }))
    );
    // On the hub from the start, for your other machines to open.
    assert_eq!(
        parse(&["web", "new", "--remote"]).unwrap().command,
        Some(Command::Web(Web::New { remote: true }))
    );
    assert!(parse(&["web", "new", "--elsewhere"]).is_err());
    // What a session started that way is started with, and a worker of one that's there.
    assert!(parse(&["--remote", "--server"]).unwrap().remote);
    assert!(!parse(&["--server"]).unwrap().remote);
    assert_eq!(
        parse(&["web", "factory"]).unwrap().command,
        Some(Command::Web(Web::Factory(None)))
    );
    // Started by a session, it runs on that session's backend.
    assert_eq!(
        parse(&["web", "factory", "7"]).unwrap().command,
        Some(Command::Web(Web::Factory(Some(7))))
    );
    assert!(parse(&["web", "factory", "7", "8"]).is_err());
    // The machine's standby: started if it isn't running, by the app or by hand, and
    // stopped; `--standby` is what its server is started with.
    assert_eq!(
        parse(&["web", "standby"]).unwrap().command,
        Some(Command::Web(Web::Standby))
    );
    assert_eq!(
        parse(&["standby"]).unwrap().command,
        Some(Command::Standby { off: false })
    );
    assert_eq!(
        parse(&["standby", "off"]).unwrap().command,
        Some(Command::Standby { off: true })
    );
    assert!(parse(&["standby", "sideways"]).is_err());
    assert!(parse(&["--standby", "--server"]).unwrap().standby);
    assert!(!parse(&["--server"]).unwrap().standby);
    assert_eq!(
        parse(&["tickets", "add"]).unwrap().command,
        Some(Command::Tickets(Tickets::Add))
    );
    for (args, tickets) in [
        (&["tickets", "list"][..], Tickets::List(None)),
        (
            &["ticket", "ls", "review"],
            Tickets::List(Some("review".into())),
        ),
        (&["tickets", "show", "T-3"], Tickets::Show("T-3".into())),
        (&["tickets", "edit", "3"], Tickets::Edit("3".into())),
        (&["tickets", "rm", "t3"], Tickets::Remove("t3".into())),
    ] {
        assert_eq!(
            parse(args).unwrap().command,
            Some(Command::Tickets(tickets)),
            "{args:?}"
        );
    }
    for needs_an_id in ["show", "edit", "rm"] {
        assert!(parse(&["tickets", needs_an_id]).is_err(), "{needs_an_id}");
    }
    assert!(parse(&["tickets", "show", "T-3", "T-4"]).is_err());
    assert!(parse(&["tickets"]).is_err());
    assert!(parse(&["tickets", "add", "more"]).is_err());
    assert!(parse(&["web", "factory", "now"]).is_err());
    assert!(parse(&["web", "chef"]).is_err());
    assert!(parse(&["web"]).is_err());
    assert_eq!(
        parse(&["attach"]).unwrap().command,
        Some(Command::Attach(None))
    );
    assert_eq!(
        parse(&["attach", "42"]).unwrap().command,
        Some(Command::Attach(Some(42)))
    );
    assert_eq!(
        parse(&["kill", "42"]).unwrap().command,
        Some(Command::Kill(42))
    );
    assert!(parse(&["kill"]).is_err());
    assert!(parse(&["attach", "nope"]).is_err());
    assert!(parse(&["ls", "extra"]).is_err());
    assert!(parse(&["--foreground", "ls"]).is_err());
}

#[test]
fn parses_foreground_and_server() {
    assert!(parse(&["--foreground"]).unwrap().foreground);
    assert!(parse(&["--server"]).unwrap().server);
}

#[test]
fn parses_chef_and_chef_off() {
    let chef = parse(&["chef"]).unwrap();
    assert!(chef.chef && !chef.chef_off);
    for word in ["off", "stop"] {
        let off = parse(&["chef", word]).unwrap();
        assert!(off.chef_off && !off.chef, "{word}");
    }
}

#[test]
fn parses_update_and_version() {
    assert_eq!(parse(&["update"]).unwrap().command, Some(Command::Update));
    assert_eq!(parse(&["upgrade"]).unwrap().command, Some(Command::Update));
    assert!(parse(&["update", "now"]).is_err());
    assert!(parse(&["--version"]).unwrap().version);
    assert!(parse(&["-V"]).unwrap().version);
}

#[test]
fn factory_and_dev_are_kinds_of_session_that_still_take_the_flags() {
    let cli = parse(&["factory"]).unwrap();
    assert!(cli.factory && !cli.dev && !cli.chef && cli.command.is_none());
    let cli = parse(&["dev", "-c", "--model", "claude-haiku-5-5", "--server"]).unwrap();
    assert!(cli.dev && cli.server && !cli.factory);
    assert_eq!(cli.resume, Some(Resume::Latest));
    let mut settings = Settings::default();
    cli.apply(&mut settings).unwrap();
    assert_eq!(settings.model.name, "claude-haiku-5-5");
    // A factory starts one again in the conversation it had.
    let cli = parse(&["dev", "--session", "abc123", "--server"]).unwrap();
    assert_eq!((cli.dev, cli.session.as_deref()), (true, Some("abc123")));
    assert!(parse(&["dev", "--session"]).is_err());
    // Only as the first word: after a flag it's that flag's value, or an error.
    assert!(parse(&["--foreground", "factory"]).is_err());
    assert!(HELP.contains("tamale factory") && HELP.contains("tamale dev"));
}

#[test]
fn local_opens_the_desktop_app_with_what_follows_it() {
    assert_eq!(parse(&["--local"]).unwrap().local, Some(Vec::new()));
    // What follows is the app's, not tamale's: nothing of it is read here.
    let cli = parse(&["--local", "http://127.0.0.1:53124/?t=abc", "--check"]).unwrap();
    assert_eq!(
        cli.local.as_deref(),
        Some(
            &[
                "http://127.0.0.1:53124/?t=abc".to_string(),
                "--check".to_string()
            ][..]
        )
    );
    assert!(parse(&[]).unwrap().local.is_none());
    assert!(HELP.contains("cargo run --release -- --local"));
}
