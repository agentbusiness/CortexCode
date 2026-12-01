# First plan: a command-line tool in Rust

The tasks every new command-line tool starts with. The person's request decides what goes into each.

1. Interface: the request's subcommands and options in `Cli` and `Command` in `src/main.rs`, each with a doc comment, replacing `hello`.
2. Work: one file in `src/commands/` per subcommand, returning `anyhow::Result`.
3. Input and output: read files or stdin as the request says, print results to stdout and messages to stderr.
4. Tests: unit tests for the core logic in `src/lib.rs`.
5. Check: `cargo clippy` and `cargo test` pass, and each command gives the expected output with `cargo run -- ...`.
