//! Optional umbrella CLI (`llm-harnesses`) dispatching to all 9 standalone harness crates.

use harness_core::config::WorkspaceConfig;
use harness_core::contract::LaunchContext;
use harness_core::installer::{current_binary, current_receipt};
use harness_core::paths::HarnessPaths;
use harness_core::platform::atomic_write_str;
use harness_core::{Error, Result};
use serde_json::json;

const ALL_HARNESSES: &[&str] = &[
    "openclaude",
    "opencodex",
    "opencode",
    "qwencode",
    "pi",
    "omp",
    "dsh",
    "hermes",
    "vibe",
];

fn dispatch_harness(name: &str, args: &[String]) -> Result<i32> {
    match name {
        "openclaude" => openclaude_harness::run(args),
        "opencodex" => opencodex_harness::run(args),
        "opencode" | "opencode2" => opencode_harness::run(args),
        "qwencode" | "qwen" => qwencode_harness::run(args),
        "pi" => pi_harness::run(args),
        "omp" => omp_harness::run(args),
        "dsh" => dsh_harness::run(args),
        "hermes" => hermes_harness::run(args),
        "vibe" => vibe_harness::run(args),
        other => Err(Error::msg(format!(
            "Unknown harness '{other}'. Available: {}",
            ALL_HARNESSES.join(", ")
        ))),
    }
}

fn print_help() {
    println!(
        "llm-harnesses v{} — isolated, cross-platform, endpoint-agnostic coding harnesses\n\
         \n\
         USAGE:\n\
         \tllm-harnesses list\n\
         \tllm-harnesses config init [--force]\n\
         \tllm-harnesses config show\n\
         \tllm-harnesses catalog [--refresh] [--endpoint NAME] [--base-url URL]\n\
         \tllm-harnesses install <all|HARNESS>\n\
         \tllm-harnesses self-update [--check | --version VERSION]\n\
         \tllm-harnesses self-rollback\n\
         \tllm-harnesses update <all|HARNESS>\n\
         \tllm-harnesses rollback <HARNESS>\n\
         \tllm-harnesses launch <HARNESS> [ARGS...]\n\
         \n\
         HARNESSES:\n\
         \t{}\n\
         \n\
         NOTE: Every harness can also be built/downloaded as its own standalone binary\n\
         (e.g. `openclaude`, `opencodex`, `opencode`, `pi`, `omp`, `dsh`, `hermes`, `vibe`).",
        env!("CARGO_PKG_VERSION"),
        ALL_HARNESSES.join(", ")
    );
}

fn main_inner(args: &[String]) -> Result<i32> {
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        print_help();
        return Ok(0);
    };
    let paths = HarnessPaths::resolve();

    match cmd {
        "-h" | "--help" | "help" => {
            print_help();
            Ok(0)
        }
        "-V" | "--version" => {
            println!("llm-harnesses {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        "list" | "status" => {
            let rows: Vec<_> = ALL_HARNESSES
                .iter()
                .map(|h| {
                    let root = paths.install_root(h);
                    let receipt = current_receipt(&root);
                    let bin = current_binary(&root, h).ok();
                    json!({
                        "harness": h,
                        "installed": receipt.is_some(),
                        "version": receipt.map(|r| r.version),
                        "binary": bin.map(|p| p.display().to_string()),
                        "home": paths.harness_home(h).display().to_string(),
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&rows)?);
            Ok(0)
        }
        "config" => {
            let sub = args.get(1).map(|s| s.as_str()).unwrap_or("show");
            match sub {
                "init" => {
                    let file = paths.config_file();
                    if file.exists() && !args.iter().any(|a| a == "--force") {
                        return Err(Error::msg(format!(
                            "Config already exists at {} (pass --force to overwrite)",
                            file.display()
                        )));
                    }
                    atomic_write_str(&file, WorkspaceConfig::sample_toml(), 0o600)?;
                    println!("Wrote starter config to {}", file.display());
                    Ok(0)
                }
                "show" => {
                    let cfg = WorkspaceConfig::load(&paths)?;
                    println!("# Config path: {}", paths.config_file().display());
                    println!("{}", toml::to_string_pretty(&cfg)?);
                    Ok(0)
                }
                other => Err(Error::msg(format!("Unknown config subcommand: {other}"))),
            }
        }
        "catalog" => {
            let refresh = args.iter().any(|a| a == "--refresh");
            let ctx = LaunchContext::load("llm-harnesses", &args[1..], false, false)?;
            let cat = ctx.discover(refresh)?;
            println!("{}", serde_json::to_string_pretty(&cat)?);
            Ok(0)
        }
        "install" | "update" => {
            let target = args
                .get(1)
                .map(|s| s.as_str())
                .filter(|s| *s != "--client")
                .or_else(|| args.get(2).map(|s| s.as_str()))
                .unwrap_or("all");
            if target == "all" {
                for h in ALL_HARNESSES {
                    dispatch_harness(h, &["install".into()])?;
                }
                Ok(0)
            } else {
                dispatch_harness(target, &["install".into()])
            }
        }
        "rollback" => {
            let target = args
                .get(1)
                .filter(|s| *s != "--component")
                .or_else(|| args.get(2))
                .ok_or_else(|| Error::msg("Usage: llm-harnesses rollback <HARNESS>"))?;
            dispatch_harness(target, &["rollback".into()])
        }
        "launch" => {
            let target = args
                .get(1)
                .ok_or_else(|| Error::msg("Usage: llm-harnesses launch <HARNESS> [ARGS...]"))?;
            dispatch_harness(target, &args[2..])
        }
        other if ALL_HARNESSES.contains(&other) => dispatch_harness(other, &args[1..]),
        other => Err(Error::msg(format!(
            "Unknown command '{other}'. Run `llm-harnesses --help`."
        ))),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    harness_core::run_main(|| main_inner(&args));
}
