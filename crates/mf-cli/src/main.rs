//! The `meshforge` binary.

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "meshforge",
    version,
    about = "Agent-first, CPU-only 3D modeling server for game assets"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the tools, or describe one tool.
    Tools {
        /// Tool to describe.
        tool: Option<String>,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Tools { tool, json } => cmd_tools(tool.as_deref(), json),
    }
}

fn cmd_tools(tool: Option<&str>, as_json: bool) -> ExitCode {
    let registry = mf_tools::registry();
    match tool {
        None => {
            if as_json {
                let list: Vec<_> = registry
                    .tools()
                    .iter()
                    .map(|t| serde_json::json!({ "name": t.name, "category": t.category, "description": t.description }))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&list).unwrap());
            } else {
                let mut category = "";
                for t in registry.tools() {
                    if t.category != category {
                        category = t.category;
                        println!("\n[{category}]");
                    }
                    let first = t.description.split(". ").next().unwrap_or("");
                    println!("  {:<22} {}", t.name, first.trim_end_matches('.'));
                }
            }
            ExitCode::SUCCESS
        }
        Some(name) => match registry.get(name) {
            Some(t) => {
                if as_json {
                    let v = serde_json::json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema });
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                } else {
                    println!(
                        "{}\n\n{}\n\nParameters (JSON Schema):\n{}",
                        t.name,
                        t.description,
                        serde_json::to_string_pretty(&t.input_schema).unwrap()
                    );
                }
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("error: unknown tool '{name}' (run `meshforge tools` for the list)");
                ExitCode::from(2)
            }
        },
    }
}
