use anyhow::Result;
use clap::{Parser, Subcommand};

/// {{title}}
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Print more detail about what the tool does
    #[arg(short, long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Greet someone by name
    Hello {
        /// The name to greet
        name: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Hello { name } => {
            if cli.verbose {
                eprintln!("greeting {name}");
            }
            println!("Hello, {name}!");
        }
    }
    Ok(())
}
