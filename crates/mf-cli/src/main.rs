//! The `meshforge` binary.

use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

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
    /// Run an MCP server on stdin/stdout.
    Mcp {
        /// Run the engine in this process instead of relaying to a daemon.
        #[arg(long)]
        standalone: bool,
        /// Project directory (default: current directory).
        #[arg(long)]
        project: Option<PathBuf>,
    },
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
        Command::Mcp {
            standalone: _,
            project,
        } => cmd_mcp(project),
    }
}

fn project_dir(p: Option<PathBuf>) -> PathBuf {
    let dir = p.unwrap_or_else(|| std::env::current_dir().expect("current directory"));
    std::fs::create_dir_all(&dir).ok();
    dir.canonicalize().unwrap_or(dir)
}

fn cmd_mcp(project: Option<PathBuf>) -> ExitCode {
    let dir = project_dir(project);
    let engine = Arc::new(mf_tools::Engine::new(mf_tools::EngineConfig::new(dir)));
    let (store, errors) = mf_tools::Store::attach(&engine);
    for e in errors {
        eprintln!("meshforge: skipped a scene file: {}", e.message);
    }
    let handler = mf_server::McpHandler::new(engine.clone(), Arc::new(mf_tools::registry()));
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let res = rt.block_on(mf_server::mcp::serve_stdio(handler));
    store.flush(true);
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("meshforge mcp: {e}");
            ExitCode::FAILURE
        }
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
