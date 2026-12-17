use std::env;
use std::process;
use std::sync::Arc;

use pair::adapters::applications::claude_code::ClaudeCodeAdapter;
use pair::adapters::applications::cline::ClineAdapter;
use pair::adapters::applications::opencode::OpenCodeAdapter;
use pair::adapters::providers::lm_studio::LmStudioAdapter;
use pair::adapters::providers::mock_ollama::serve_mock_ollama;
use pair::adapters::providers::ollama::OllamaAdapter;
use pair::core::contracts::{LoadState, OwnershipStatus, ProviderReachability};
use pair::core::engine::PairEngine;
use pair::infra::storage::PairStorage;

fn build_default_engine() -> Result<PairEngine, Box<dyn std::error::Error>> {
    let storage = PairStorage::open(PairStorage::default_data_dir())?;
    let providers: Vec<Arc<dyn pair::core::contracts::ProviderAdapter>> = vec![
        Arc::new(OllamaAdapter::new(None)),
        Arc::new(LmStudioAdapter::new(None)),
    ];
    let apps: Vec<Arc<dyn pair::core::contracts::ApplicationAdapter>> = vec![
        Arc::new(OpenCodeAdapter::new()),
        Arc::new(ClaudeCodeAdapter::new()),
        Arc::new(ClineAdapter::new()),
    ];

    let mut allowed_roots = Vec::new();
    if let Some(home) = dirs::home_dir() {
        allowed_roots.push(home.join(".config"));
        allowed_roots.push(home.join(".claude"));
    }
    if let Some(cfg) = dirs::config_dir() {
        allowed_roots.push(cfg.join("Code"));
    }
    for env_key in ["PAIR_CLAUDE_CONFIG", "PAIR_CLINE_CONFIG"] {
        if let Ok(custom) = env::var(env_key) {
            if let Some(parent) = std::path::Path::new(&custom).parent() {
                allowed_roots.push(parent.to_path_buf());
            }
        }
    }

    Ok(PairEngine::new(storage, providers, apps, allowed_roots))
}

fn print_usage() {
    eprintln!("PAIR - Local Model Connection Manager");
    eprintln!();
    eprintln!("Usage:");
    eprintln!("  pair models                             List discovered provider models");
    eprintln!("  pair apps                               List discovered applications");
    eprintln!("  pair status                             Show full engine state and connections");
    eprintln!("  pair connect <app> <provider> <model>   Connect or switch an app to a model");
    eprintln!("  pair disconnect <app>                   Disconnect app and restore config");
    eprintln!("  pair recover                            Run startup journal recovery");
    eprintln!("  pair mock-ollama                        Run local mock Ollama server on 127.0.0.1:11434");
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(String::as_str);

    let engine = match build_default_engine() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("Failed to initialize PAIR engine: {e}");
            process::exit(1);
        }
    };

    if let Err(e) = engine.recover_on_startup().await {
        eprintln!("Warning during startup recovery: {e}");
    }

    match cmd {
        Some("models") => match engine.refresh().await {
            Ok(snap) => {
                for prov in &snap.providers {
                    if prov.reachability != ProviderReachability::Reachable {
                        eprintln!(
                            "Provider '{}' ({}) is offline.",
                            prov.name, prov.endpoint
                        );
                        process::exit(1);
                    }
                }
                if snap.models.is_empty() {
                    println!("No local models installed.");
                    return;
                }
                for m in &snap.models {
                    let status = match m.loaded {
                        LoadState::Loaded => "Loaded",
                        LoadState::Unloaded => "Available",
                        LoadState::Unknown => "Unknown",
                    };
                    let locality = if m.local { "local" } else { "cloud" };
                    println!("{:<32}  {:<10} ({locality})", m.id, status);
                }
            }
            Err(e) => {
                eprintln!("Error: {e}");
                process::exit(1);
            }
        },
        Some("apps") => match engine.refresh().await {
            Ok(snap) => {
                for a in &snap.apps {
                    let support = if a.supported { "supported" } else { "unsupported" };
                    println!(
                        "{:<12}  {:<14}  {:<12}  {}",
                        a.id, a.version, support, a.config_path
                    );
                    if let Some(ref reason) = a.support_reason {
                        println!("  note: {reason}");
                    }
                }
            }
            Err(e) => {
                eprintln!("Error: {e}");
                process::exit(1);
            }
        },
        Some("status") => match engine.refresh().await {
            Ok(snap) => {
                println!("=== Providers ===");
                for p in &snap.providers {
                    println!("  {} ({}) -> {:?}", p.id, p.endpoint, p.reachability);
                }
                println!("=== Applications ===");
                for a in &snap.apps {
                    println!(
                        "  {} v{} [{}] ({})",
                        a.id, a.version, a.scope, a.config_path
                    );
                }
                println!("=== Connections ===");
                if snap.connections.is_empty() {
                    println!("  (none)");
                }
                for c in &snap.connections {
                    match c.status {
                        OwnershipStatus::Configured => println!(
                            "  {} [{}]: {}/{}",
                            c.app_id,
                            c.scope,
                            c.provider_id.as_deref().unwrap_or("?"),
                            c.model_id.as_deref().unwrap_or("?")
                        ),
                        OwnershipStatus::Disconnected => {
                            println!("  {} [{}]: disconnected", c.app_id, c.scope)
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("Error: {e}");
                process::exit(1);
            }
        },
        Some("connect") => {
            if args.len() < 5 {
                eprintln!("Usage: pair connect <app_id> <provider_id> <model_id>");
                process::exit(2);
            }
            match engine.connect(&args[2], &args[3], &args[4]).await {
                Ok(summary) => println!("{}", summary.message),
                Err(e) => {
                    eprintln!("Connect failed: {e}");
                    process::exit(1);
                }
            }
        }
        Some("disconnect") => {
            if args.len() < 3 {
                eprintln!("Usage: pair disconnect <app_id>");
                process::exit(2);
            }
            match engine.disconnect(&args[2]).await {
                Ok(summary) => println!("{}", summary.message),
                Err(e) => {
                    eprintln!("Disconnect failed: {e}");
                    process::exit(1);
                }
            }
        }
        Some("recover") => match engine.recover_on_startup().await {
            Ok(notes) => {
                if notes.is_empty() {
                    println!("No pending journal operations to recover.");
                } else {
                    for n in notes {
                        println!("{n}");
                    }
                }
            }
            Err(e) => {
                eprintln!("Recovery failed: {e}");
                process::exit(1);
            }
        },
        Some("mock-ollama") => {
            if let Err(e) = serve_mock_ollama("127.0.0.1:11434").await {
                eprintln!("Mock Ollama server failed: {e}");
                process::exit(1);
            }
        }
        _ => {
            print_usage();
            process::exit(2);
        }
    }
}
