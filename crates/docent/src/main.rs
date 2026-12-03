use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "docent", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 전사 한 건을 찍는다(parity-diff 파일 방식이 쓴다).
    #[command(name = "__transcript", hide = true)]
    Transcript { host: String, file: PathBuf },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Some(Command::Transcript { .. }) => {
            eprintln!("docent: __transcript: not implemented yet");
            ExitCode::from(2)
        }
        None => {
            let _ = Cli::command().print_help();
            ExitCode::SUCCESS
        }
    }
}
