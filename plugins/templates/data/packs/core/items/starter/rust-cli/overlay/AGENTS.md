# {{name}}

{{title}}: a command-line tool written in Rust. Arguments, subcommands and help text come from
clap's derive macros; errors are `anyhow` errors that print a message and end with a failure code.
It builds to one binary with no runtime to install.

## Where things go

- `src/main.rs`: the `Cli` struct (global options), the `Command` enum (one variant per subcommand) and `main`.
- `src/commands/<name>.rs`: the work of one subcommand, once it is more than a few lines, as `pub fn run(...) -> Result<()>`.
- `src/lib.rs`: logic other files share and unit tests reach.
- `Cargo.toml`: dependencies, added with `cargo add <crate>@<version>`.

## Commands

- `cargo run -- <arguments>`: build and run the tool (`cargo run -- --help` lists its commands).
- `cargo test`: the tests; `cargo clippy`: lints; `cargo fmt`: formatting.
- `cargo build --release`: the finished binary at `target/release/{{name}}`.
- `cargo install --path .`: install it as the `{{name}}` command on this computer.

## Rules

1. Results go to stdout, messages and progress to stderr, so the output can be piped.
2. Errors carry context (`.with_context(|| format!("reading {path}"))`) and the tool exits non-zero; no `unwrap()` on input or files.
3. Every option and subcommand has a doc comment; clap turns it into `--help`.
4. Check a change by running `cargo clippy` and `cargo test`, then the changed command with `cargo run -- ...`.
