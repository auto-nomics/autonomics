//! CLI parsing tests — wired into `cli.rs` via `#[path]` (the
//! `commands/run_tests.rs` convention). The app is binary-only, so the
//! tests construct the parser directly with `try_parse_from`.

use clap::Parser;

use crate::cli::{Cli, Command};

#[test]
fn bare_invocation_has_no_command() {
    let cli = parse(&[]).unwrap();
    assert!(cli.command.is_none(), "the guide path handles this");
}

#[test]
fn tui_parses_its_flags() {
    let Command::Tui(args) = parse(&["tui", "--nocapture"]).unwrap().command.unwrap() else {
        panic!("tui subcommand");
    };
    assert!(args.nocapture);
    assert!(
        !parse(&["tui", "--config", "x.toml"]).is_ok(),
        "there is no TUI configuration file; see `autonomics config`"
    );
}

fn parse(argv: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("autonomics").chain(argv.iter().copied()))
}

#[test]
fn serve_parses_bare_and_actions() {
    let Command::Serve(args) = parse(&["serve"]).unwrap().command.unwrap() else {
        panic!("serve subcommand");
    };
    assert!(args.action.is_none());

    let Command::Serve(args) = parse(&["serve", "status"]).unwrap().command.unwrap() else {
        panic!("serve status subcommand");
    };
    assert!(matches!(args.action, Some(crate::cli::ServeAction::Status)));

    let Command::Serve(args) = parse(&["serve", "stop"]).unwrap().command.unwrap() else {
        panic!("serve stop subcommand");
    };
    assert!(matches!(args.action, Some(crate::cli::ServeAction::Stop)));

    let Command::Serve(args) = parse(&["serve", "restart"]).unwrap().command.unwrap() else {
        panic!("serve restart subcommand");
    };
    assert!(matches!(
        args.action,
        Some(crate::cli::ServeAction::Restart)
    ));
}

#[test]
fn serve_daemon_flag_is_gone() {
    // Daemon mode is the only mode now — the flag was removed.
    let error = parse(&["serve", "--daemon"]).unwrap_err();
    assert!(
        error.to_string().to_lowercase().contains("unexpected"),
        "{error}"
    );
}

#[test]
fn serve_start_is_not_a_subcommand() {
    // The dead `Start` variant was removed; `serve start` must be a
    // parse error, not a runtime panic.
    let error = parse(&["serve", "start"]).unwrap_err();
    assert!(
        error.to_string().to_lowercase().contains("unrecognized"),
        "{error}"
    );
}

#[test]
fn removed_provisioning_subcommands_are_rejected() {
    // `prepare`, `panels`, `cache`, `vault`, `compute` and the hidden
    // `askpass` bridge went away with the data-analysis stack.
    for name in ["prepare", "panels", "cache", "vault", "compute", "askpass"] {
        let error = parse(&[name]).unwrap_err();
        assert!(
            error.to_string().to_lowercase().contains("unrecognized"),
            "{name}: {error}"
        );
    }
}

#[test]
fn clap_metadata_is_self_consistent() {
    // Panics on command-name collisions, missing helps, or invalid
    // argument syntax — the debug assertions clap builds for tests.
    use clap::CommandFactory;
    Cli::command().debug_assert();
}
