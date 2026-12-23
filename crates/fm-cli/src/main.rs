//! The `forgeron-mcp` binary (§15.1): daemon, stdio MCP server, CLI tool calls, scripts.

mod args;

use base64::Engine as _;
use clap::{Parser, Subcommand};
use fm_server::client::{self, Session};
use fm_server::daemon::{DaemonInfo, DaemonOptions, Paths};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "forgeron-mcp",
    version,
    about = "Agent-first, CPU-only 3D modeling server for game assets",
    long_about = concat!("Agent-first, CPU-only 3D modeling server for game assets.\n\n\
Any tool runs as a subcommand, sent to the project's daemon (started automatically):\n  \
forgeron-mcp create_object house\n  \
forgeron-mcp create_box house --size 4,3,4 --center 0,1.5,0\n  \
forgeron-mcp extrude house --faces 5 --distance 1.5 --group roof\n  \
forgeron-mcp render house -o house.png\n\n\
Run `forgeron-mcp tools` for the list and `forgeron-mcp tools <tool>` for a tool's options.\nRead `forgeron-mcp guide` before modeling: how to build an asset that matches its reference.\n\n\
Modeling rules:\n", fm_tools::one_skin_rule!(), "\n", fm_tools::overlap_rule!()),
    allow_external_subcommands = true
)]
struct Cli {
    /// Project directory (default: the current directory).
    #[arg(long, global = true)]
    project: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon in the foreground, or manage it (start, stop, status, logs).
    Daemon {
        #[command(subcommand)]
        action: Option<DaemonAction>,
        /// Exit after this long without requests (e.g. 30m, 2h; "off" to disable).
        #[arg(long, default_value = "30m", global = true)]
        idle_timeout: String,
        /// TCP port on 127.0.0.1 (0 = any free port).
        #[arg(long, default_value_t = 0, global = true)]
        port: u16,
    },
    /// Run an MCP server on stdin/stdout (relays to the project's daemon).
    Mcp {
        /// Run the engine in this process instead of relaying to a daemon.
        #[arg(long)]
        standalone: bool,
        /// List only these tools: comma-separated categories or tool names (e.g. "nodes,primitives,modeling").
        /// server, scene and render tools are always listed. Default: every tool.
        #[arg(long)]
        tools: Option<String>,
    },
    /// Call a tool with JSON arguments: forgeron-mcp call extrude --json '{"object":"house",...}'
    Call {
        tool: String,
        /// Tool arguments as a JSON object.
        #[arg(long, default_value = "{}")]
        json: String,
        /// Write images here (default: .forgeron-mcp/renders/).
        #[arg(short, long)]
        output: Option<String>,
    },
    /// Run a script: one CLI call per line (without "forgeron-mcp"), # comments.
    Run {
        script: PathBuf,
        /// Keep going after a failing line.
        #[arg(long)]
        continue_on_error: bool,
        /// Print each result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List the tools, or describe one tool.
    Tools {
        tool: Option<String>,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
        /// Print the full reference in Markdown (docs/TOOLS.md).
        #[arg(long)]
        markdown: bool,
    },
    /// Print the modeling guide (docs/MODELING.md): the overview, one topic, or "all".
    Guide {
        /// Topic key (e.g. blockout, shaping, detail, checking), or "all". Omit for the overview and the list.
        topic: Option<String>,
    },
    #[command(external_subcommand)]
    Tool(Vec<String>),
}

#[derive(Subcommand, Clone)]
enum DaemonAction {
    /// Start the daemon in the background (no-op if running).
    Start,
    /// Stop the running daemon (it saves the scene first).
    Stop,
    /// Show whether a daemon is running, its port, version and uptime.
    Status,
    /// Print the end of the daemon log.
    Logs {
        /// Number of lines.
        #[arg(short = 'n', long, default_value_t = 40)]
        lines: usize,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let project = project_dir(cli.project.clone());
    let paths = Paths::new(&project);
    match cli.command {
        Command::Tools { markdown: true, .. } => {
            print!("{}", fm_tools::docs::tools_markdown(&fm_tools::registry()));
            ExitCode::SUCCESS
        }
        Command::Tools { tool, json, .. } => cmd_tools(tool.as_deref(), json),
        Command::Guide { topic } => match fm_tools::guide::text(topic.as_deref()) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {}", e.message);
                if let Some(h) = e.hint {
                    eprintln!("hint: {h}");
                }
                ExitCode::from(2)
            }
        },
        Command::Mcp { standalone, tools } => {
            let filter = match tools
                .map(|t| fm_server::mcp::ToolFilter::parse(&t, &fm_tools::registry()))
                .transpose()
            {
                Ok(f) => f.unwrap_or_default(),
                Err(e) => return usage(&format!("--tools: {e}")),
            };
            if standalone {
                cmd_mcp_standalone(project, filter)
            } else {
                rt(true).block_on(async {
                    match fm_server::relay::serve_stdio(paths, filter).await {
                        Ok(()) => ExitCode::SUCCESS,
                        Err(e) => {
                            eprintln!("forgeron-mcp mcp: {e}");
                            ExitCode::FAILURE
                        }
                    }
                })
            }
        }
        Command::Daemon {
            action,
            idle_timeout,
            port,
        } => cmd_daemon(&paths, action, &idle_timeout, port),
        Command::Call { tool, json, output } => {
            let args: Value = match serde_json::from_str(&json) {
                Ok(v @ Value::Object(_)) => v,
                _ => return usage("--json must be a JSON object"),
            };
            rt(false).block_on(async {
                let session = match open(&paths).await {
                    Ok(s) => s,
                    Err(e) => return daemon_error(e),
                };
                let opts = args::CliOpts {
                    json: true,
                    output,
                    project: None,
                };
                let code = call_and_print(&session, &paths, &tool, args, &opts).await;
                let _ = session.cancel().await;
                code
            })
        }
        Command::Run {
            script,
            continue_on_error,
            json,
        } => cmd_run(&paths, &script, continue_on_error, json),
        Command::Tool(tokens) => {
            let (tool, rest) = tokens.split_first().expect("external subcommand name");
            let (args, opts) = match tool_args(tool, rest) {
                Ok(v) => v,
                Err(e) => return usage(&e),
            };
            let paths = match &opts.project {
                Some(p) => Paths::new(&project_dir(Some(PathBuf::from(p)))),
                None => paths,
            };
            rt(false).block_on(async {
                let session = match open(&paths).await {
                    Ok(s) => s,
                    Err(e) => return daemon_error(e),
                };
                let code = call_and_print(&session, &paths, tool, args, &opts).await;
                let _ = session.cancel().await;
                code
            })
        }
    }
}

fn rt(multi: bool) -> tokio::runtime::Runtime {
    if multi {
        tokio::runtime::Runtime::new()
    } else {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    }
    .expect("tokio runtime")
}

fn usage(msg: &str) -> ExitCode {
    eprintln!("error: {msg}");
    ExitCode::from(2)
}

fn daemon_error(msg: String) -> ExitCode {
    eprintln!("error: {msg}");
    ExitCode::from(3)
}

fn project_dir(p: Option<PathBuf>) -> PathBuf {
    let dir = p.unwrap_or_else(|| std::env::current_dir().expect("current directory"));
    std::fs::create_dir_all(&dir).ok();
    dir.canonicalize().unwrap_or(dir)
}

/// Tool arguments from CLI tokens, using the tool's schema.
fn tool_args(tool: &str, rest: &[String]) -> Result<(Value, args::CliOpts), String> {
    let registry = fm_tools::registry();
    let spec = registry.get(tool).ok_or_else(|| {
        format!("unknown command or tool '{tool}' (run `forgeron-mcp tools` for the list, `forgeron-mcp --help` for commands)")
    })?;
    args::parse(&spec.input_schema, rest)
}

/// An MCP session with the project's daemon, starting it if needed. Tries
/// `daemon.json` first (fast path), then discovery and auto-start.
async fn open(paths: &Paths) -> Result<Session, String> {
    if let Some(info) = DaemonInfo::read(paths)
        && let Ok(s) = client::connect(&info).await
    {
        warn_version(&s);
        return Ok(s);
    }
    let info = client::ensure_daemon(paths, true, None).await?;
    let s = client::connect(&info).await?;
    Ok(s)
}

fn warn_version(s: &Session) {
    if let Some(v) = s
        .peer_info()
        .and_then(|i| i.server_info.clone())
        .map(|i| i.version)
        && v != env!("CARGO_PKG_VERSION")
    {
        eprintln!(
            "forgeron-mcp: the running daemon is version {v}, this binary is {}; run `forgeron-mcp daemon stop` to restart it",
            env!("CARGO_PKG_VERSION")
        );
    }
}

/// Result of one call: JSON, error flag, images.
struct CallOut {
    json: Value,
    error: bool,
    images: Vec<Vec<u8>>,
}

fn unpack(r: CallToolResult) -> CallOut {
    let mut json = Value::Null;
    let mut images = Vec::new();
    for c in r.content {
        match c {
            ContentBlock::Text(t) if json.is_null() => {
                json = serde_json::from_str(&t.text).unwrap_or(Value::String(t.text));
            }
            ContentBlock::Image(i) => {
                if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(i.data.as_bytes()) {
                    images.push(b);
                }
            }
            _ => {}
        }
    }
    CallOut {
        json,
        error: r.is_error.unwrap_or(false),
        images,
    }
}

/// Where image `i` of `n` goes.
fn image_path(
    paths: &Paths,
    opts: &args::CliOpts,
    tool: &str,
    args: &Value,
    i: usize,
    n: usize,
) -> PathBuf {
    let suffix = if n > 1 {
        format!("_{}", i + 1)
    } else {
        String::new()
    };
    match &opts.output {
        Some(o) => {
            let p = PathBuf::from(o);
            if n > 1 {
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
                p.with_file_name(format!("{stem}{suffix}.png"))
            } else {
                p
            }
        }
        None => {
            let obj = args["object"].as_str().unwrap_or("scene");
            paths.renders().join(format!("{obj}-{tool}{suffix}.png"))
        }
    }
}

async fn call_and_print(
    session: &Session,
    paths: &Paths,
    tool: &str,
    args: Value,
    opts: &args::CliOpts,
) -> ExitCode {
    let out = match client::call_tool(session, tool, args.clone()).await {
        Ok(r) => unpack(r),
        Err(e) => return daemon_error(e),
    };
    let mut saved = Vec::new();
    for (i, png) in out.images.iter().enumerate() {
        let p = image_path(paths, opts, tool, &args, i, out.images.len());
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match std::fs::write(&p, png) {
            Ok(()) => saved.push(p),
            Err(e) => eprintln!("error: cannot write {}: {e}", p.display()),
        }
    }
    if opts.json {
        let mut v = out.json.clone();
        if !saved.is_empty()
            && let Value::Object(m) = &mut v
        {
            m.insert(
                "images_saved".into(),
                saved
                    .iter()
                    .map(|p| Value::String(p.display().to_string()))
                    .collect(),
            );
        }
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
    } else if out.error {
        print_error(&out.json);
    } else {
        print_summary(tool, &out.json, &saved);
    }
    if out.error {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn print_error(v: &Value) {
    let v = if v["error"].is_object() {
        &v["error"]
    } else {
        v
    };
    let code = v["code"].as_str().unwrap_or("ERROR");
    let msg = v["message"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| v.to_string());
    eprintln!("error {code}: {msg}");
    if let Some(h) = v["hint"].as_str() {
        eprintln!("hint: {h}");
    }
}

/// Human-readable summary: header line, then one line per field (long values cut).
fn print_summary(tool: &str, v: &Value, saved: &[PathBuf]) {
    let mut head = format!("ok: {tool}");
    if let Some(o) = v["object"].as_str() {
        head.push_str(&format!(" {o}"));
    }
    if let Some(n) = v["node"].as_str() {
        head.push_str(&format!(" / {n}"));
    }
    if let Some(ver) = v["version"].as_u64() {
        head.push_str(&format!(" (version {ver})"));
    }
    println!("{head}");
    let mut cut = false;
    if let Value::Object(m) = v {
        for (k, val) in m {
            if matches!(k.as_str(), "object" | "node" | "version") {
                continue;
            }
            let mut s = match val {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            if s.chars().count() > 160 {
                s = s.chars().take(157).collect::<String>() + "...";
                cut = true;
            }
            println!("  {k}: {s}");
        }
    }
    for p in saved {
        println!("  image: {}", p.display());
    }
    if cut {
        println!("  (values cut; add --json for the full result)");
    }
}

fn cmd_run(paths: &Paths, script: &Path, continue_on_error: bool, json: bool) -> ExitCode {
    let text = match std::fs::read_to_string(script) {
        Ok(t) => t,
        Err(e) => return usage(&format!("cannot read {}: {e}", script.display())),
    };
    rt(false).block_on(async {
        let session = match open(paths).await {
            Ok(s) => s,
            Err(e) => return daemon_error(e),
        };
        let mut failed = 0;
        let mut ran = 0;
        for (n, line) in text.lines().enumerate() {
            let tokens = match args::split_line(line) {
                Ok(t) if t.is_empty() => continue,
                Ok(t) => t,
                Err(e) => {
                    eprintln!("line {}: {e}", n + 1);
                    failed += 1;
                    if continue_on_error {
                        continue;
                    }
                    break;
                }
            };
            ran += 1;
            if !json {
                println!("> {}", line.trim());
            }
            let parsed = if tokens[0] == "call" {
                match tokens.as_slice() {
                    [_, tool, flag, j] if flag == "--json" => serde_json::from_str::<Value>(j)
                        .map_err(|e| format!("invalid JSON: {e}"))
                        .map(|a| {
                            (
                                tool.clone(),
                                a,
                                args::CliOpts {
                                    json,
                                    ..Default::default()
                                },
                            )
                        }),
                    _ => Err("use: call <tool> --json '{...}'".to_string()),
                }
            } else {
                tool_args(&tokens[0], &tokens[1..]).map(|(a, mut o)| {
                    o.json |= json;
                    (tokens[0].clone(), a, o)
                })
            };
            let code = match parsed {
                Ok((tool, a, o)) => call_and_print(&session, paths, &tool, a, &o).await,
                Err(e) => {
                    eprintln!("line {}: {e}", n + 1);
                    ExitCode::from(2)
                }
            };
            if code != ExitCode::SUCCESS {
                failed += 1;
                eprintln!("line {} failed", n + 1);
                if !continue_on_error {
                    break;
                }
            }
        }
        let _ = session.cancel().await;
        if !json {
            println!("{ran} command(s), {failed} failed");
        }
        if failed > 0 {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        }
    })
}

fn cmd_daemon(paths: &Paths, action: Option<DaemonAction>, idle: &str, port: u16) -> ExitCode {
    let idle_timeout = match fm_server::daemon::parse_duration(idle) {
        Ok(d) => d,
        Err(e) => return usage(&e),
    };
    match action {
        None => {
            let opts = DaemonOptions {
                project: paths.project.clone(),
                port,
                idle_timeout,
            };
            match rt(true).block_on(fm_server::daemon::run(opts)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("forgeron-mcp daemon: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(DaemonAction::Start) => rt(false).block_on(async {
            match client::ensure_daemon(paths, true, Some(idle)).await {
                Ok(info) => {
                    println!(
                        "daemon running: pid {} port {} (project {})",
                        info.pid,
                        info.port,
                        paths.project.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => daemon_error(e),
            }
        }),
        Some(DaemonAction::Stop) => rt(false).block_on(async {
            match client::stop(paths).await {
                Ok(Some(info)) => {
                    println!("daemon stopped (pid {})", info.pid);
                    ExitCode::SUCCESS
                }
                Ok(None) => {
                    println!("no daemon running for {}", paths.project.display());
                    ExitCode::SUCCESS
                }
                Err(e) => daemon_error(e),
            }
        }),
        Some(DaemonAction::Status) => rt(false).block_on(async {
            match client::find_running(paths).await {
                Some((_, h)) => {
                    println!(
                        "running: pid {} port {} version {} uptime {}s objects {} idle timeout {}",
                        h["pid"],
                        h["port"],
                        h["version"].as_str().unwrap_or("?"),
                        h["uptime_s"],
                        h["objects"],
                        h["idle_timeout_s"]
                            .as_u64()
                            .map(|s| format!("{s}s"))
                            .unwrap_or("off".into())
                    );
                    ExitCode::SUCCESS
                }
                None => {
                    println!("not running (project {})", paths.project.display());
                    ExitCode::from(3)
                }
            }
        }),
        Some(DaemonAction::Logs { lines }) => match std::fs::read_to_string(paths.log()) {
            Ok(t) => {
                let all: Vec<&str> = t.lines().collect();
                for l in &all[all.len().saturating_sub(lines)..] {
                    println!("{l}");
                }
                ExitCode::SUCCESS
            }
            Err(_) => {
                println!("no log yet at {}", paths.log().display());
                ExitCode::SUCCESS
            }
        },
    }
}

fn cmd_mcp_standalone(dir: PathBuf, filter: fm_server::mcp::ToolFilter) -> ExitCode {
    let paths = Paths::new(&dir);
    let _lock = match fm_server::daemon::lock_project(&paths) {
        Ok(l) => l,
        Err(fm_server::daemon::DaemonError::AlreadyRunning) => {
            eprintln!(
                "forgeron-mcp mcp: another Forgeron MCP process owns {}; run `forgeron-mcp mcp` without --standalone to share \
its scene, or stop it first (`forgeron-mcp daemon stop`)",
                dir.display()
            );
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("forgeron-mcp mcp: {e}");
            return ExitCode::FAILURE;
        }
    };
    let engine = Arc::new(fm_tools::Engine::new(fm_tools::EngineConfig::new(dir)));
    let (store, errors) = fm_tools::Store::attach(&engine);
    for e in errors {
        eprintln!("forgeron-mcp: skipped a scene file: {}", e.message);
    }
    let handler = fm_server::McpHandler::new(engine.clone(), Arc::new(fm_tools::registry()))
        .with_filter(filter);
    let runtime = rt(true);
    let stop_preview = fm_server::preview::CancellationToken::new();
    fm_server::preview::PreviewServer::new(&engine, runtime.handle().clone(), stop_preview.clone())
        .remember(paths.preview())
        .install();
    let res = runtime.block_on(fm_server::mcp::serve_stdio(handler));
    stop_preview.cancel();
    store.flush(true);
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("forgeron-mcp mcp: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_tools(tool: Option<&str>, as_json: bool) -> ExitCode {
    let registry = fm_tools::registry();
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
                    println!("{}\n\n{}\n\nOptions:", t.name, t.description);
                    print_options(t);
                }
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("error: unknown tool '{name}' (run `forgeron-mcp tools` for the list)");
                ExitCode::from(2)
            }
        },
    }
}

/// CLI options of a tool, from its schema.
fn print_options(t: &fm_tools::ToolSpec) {
    let props = t.input_schema["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let required: Vec<&str> = t.input_schema["required"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for (k, p) in &props {
        let name = if k == "object" {
            "<object>".to_string()
        } else {
            format!("--{}", k.replace('_', "-"))
        };
        let req = if required.contains(&k.as_str()) {
            " (required)"
        } else {
            ""
        };
        let desc = p["description"].as_str().unwrap_or("");
        println!("  {name:<22} {desc}{req}");
    }
    if props.contains_key("selector") && !props.contains_key("faces") {
        println!(
            "  {:<22} shortcut for --selector '{{\"faces\":\"12-16\"}}'",
            "--faces"
        );
    }
    if props.contains_key("selector") && !props.contains_key("group") {
        println!(
            "  {:<22} shortcut for --selector '{{\"group\":\"roof\"}}'",
            "--group"
        );
    }
    println!("  {:<22} print the exact JSON result", "--json");
    println!(
        "  {:<22} image file (default: .forgeron-mcp/renders/)",
        "-o, --output"
    );
}
