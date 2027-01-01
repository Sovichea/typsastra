mod protocol;
mod tools;

use protocol::{
    negotiate_protocol_version, read_next_message, write_response, JsonRpcIncoming, JsonRpcResponse,
};
use serde_json::{json, Value};
use std::io::{self, BufReader};
use std::path::PathBuf;
use tools::{dispatch_tool_call, list_tool_definitions, ServerContext};
use typsastra_language_core::{
    install_custom_hunspell_dictionary_to_dir, install_hunspell_dictionary_to_dir,
    list_hunspell_catalog_in_dir, remove_hunspell_dictionary_from_dir,
    CustomHunspellInstallRequest,
};

#[derive(Default)]
struct GlobalOptions {
    workspace: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    config_dir: Option<PathBuf>,
}

fn print_help() {
    eprintln!(
        "\
typsastra-mcp {}
Headless stdio MCP server and dictionary manager for Typsastra complex-script & multilingual authoring.

USAGE:
  typsastra-mcp [serve] [OPTIONS]
  typsastra-mcp dict list [--json] [OPTIONS]
  typsastra-mcp dict install <LOCALE...> [OPTIONS]
  typsastra-mcp dict remove <LOCALE...> [OPTIONS]
  typsastra-mcp dict load-custom --locale <ID> --aff <PATH> --dic <PATH> [CUSTOM_OPTIONS] [OPTIONS]

GLOBAL OPTIONS:
  --workspace <PATH>     Default Typst workspace root (also enforces write containment)
  --data-dir <PATH>      Override Typsastra data directory (env: TYPSASTRA_DATA_DIR)
  --config-dir <PATH>    Override Typsastra config directory (env: TYPSASTRA_CONFIG_DIR)
  -h, --help             Print help
  -V, --version          Print version

CUSTOM DICTIONARY OPTIONS (`dict load-custom`):
  --locale <ID>          Custom locale identifier (e.g. `km_Latn` or `custom_med`)
  --aff <PATH>           Path to Hunspell `.aff` file
  --dic <PATH>           Path to Hunspell `.dic` file
  --language-tag <TAG>   BCP-47 language tag (e.g. `lo-LA`, `fr-FR`)
  --display-name <NAME>  Human-readable dictionary name
  --pattern <REGEX>      Optional word-matching regex pattern
  --license <SPDX>       License identifier (default: `LicenseRef-User-Provided`)
",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_global_flag(
    args: &[String],
    idx: &mut usize,
    opts: &mut GlobalOptions,
) -> Result<bool, String> {
    match args[*idx].as_str() {
        "--workspace" => {
            *idx += 1;
            let val = args.get(*idx).ok_or("--workspace requires a path")?;
            opts.workspace = Some(PathBuf::from(val));
            Ok(true)
        }
        "--data-dir" => {
            *idx += 1;
            let val = args.get(*idx).ok_or("--data-dir requires a path")?;
            opts.data_dir = Some(PathBuf::from(val));
            Ok(true)
        }
        "--config-dir" => {
            *idx += 1;
            let val = args.get(*idx).ok_or("--config-dir requires a path")?;
            opts.config_dir = Some(PathBuf::from(val));
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn run_dict_cli(args: &[String]) -> Result<(), String> {
    let Some(subcmd) = args.first().map(String::as_str) else {
        print_help();
        return Err(
            "Expected `dict` subcommand: list, install, remove, or load-custom.".to_string(),
        );
    };

    let mut global = GlobalOptions::default();
    let mut json_output = false;
    let mut positional = Vec::<String>::new();

    let mut custom_locale = None::<String>;
    let mut custom_aff = None::<PathBuf>;
    let mut custom_dic = None::<PathBuf>;
    let mut custom_lang_tag = None::<String>;
    let mut custom_display_name = None::<String>;
    let mut custom_pattern = None::<String>;
    let mut custom_license = None::<String>;

    let mut idx = 1usize;
    while idx < args.len() {
        if parse_global_flag(args, &mut idx, &mut global)? {
            idx += 1;
            continue;
        }
        match args[idx].as_str() {
            "--json" => json_output = true,
            "--locale" => {
                idx += 1;
                custom_locale = Some(args.get(idx).ok_or("--locale requires a value")?.clone());
            }
            "--aff" => {
                idx += 1;
                custom_aff = Some(PathBuf::from(args.get(idx).ok_or("--aff requires a path")?));
            }
            "--dic" => {
                idx += 1;
                custom_dic = Some(PathBuf::from(args.get(idx).ok_or("--dic requires a path")?));
            }
            "--language-tag" => {
                idx += 1;
                custom_lang_tag = Some(
                    args.get(idx)
                        .ok_or("--language-tag requires a value")?
                        .clone(),
                );
            }
            "--display-name" => {
                idx += 1;
                custom_display_name = Some(
                    args.get(idx)
                        .ok_or("--display-name requires a value")?
                        .clone(),
                );
            }
            "--pattern" => {
                idx += 1;
                custom_pattern = Some(args.get(idx).ok_or("--pattern requires a value")?.clone());
            }
            "--license" => {
                idx += 1;
                custom_license = Some(args.get(idx).ok_or("--license requires a value")?.clone());
            }
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            flag if flag.starts_with('-') => {
                return Err(format!(
                    "Unknown flag '{flag}'. Run with `--help` for usage."
                ));
            }
            item => positional.push(item.to_string()),
        }
        idx += 1;
    }

    let ctx = ServerContext::new(global.workspace, global.data_dir, global.config_dir)?;
    let data_dir = ctx.data_dir.as_deref().ok_or_else(|| {
        "Unable to resolve data directory; pass `--data-dir <PATH>` or set `TYPSASTRA_DATA_DIR`."
            .to_string()
    })?;

    match subcmd {
        "list" => {
            let catalog = list_hunspell_catalog_in_dir(Some(data_dir));
            let active = ctx.registry.provider_capabilities()?;
            if json_output {
                let out = serde_json::to_string_pretty(&json!({
                    "dataDirectory": data_dir.to_string_lossy(),
                    "activeProviders": active,
                    "catalog": catalog
                }))
                .map_err(|e| e.to_string())?;
                println!("{out}");
            } else {
                println!("Data directory: {}", data_dir.display());
                println!("\nActive providers ({}):", active.len());
                for p in &active {
                    println!(
                        "  [installed] {:<20} ({:<8} | {:<8} | {})",
                        p.id, p.language_tag, p.support_level, p.display_name
                    );
                }
                let available: Vec<_> = catalog.iter().filter(|e| !e.installed).collect();
                println!("\nAvailable catalog dictionaries ({}):", available.len());
                for entry in available {
                    println!(
                        "  [available] {:<14} ({:<8} | {:>7.1} KB | {})",
                        entry.locale,
                        entry.language_tag,
                        entry.download_size as f64 / 1024.0,
                        entry.display_name
                    );
                }
            }
            Ok(())
        }
        "install" => {
            if positional.is_empty() {
                return Err("Provide at least one locale to install (e.g. `typsastra-mcp dict install lo_LA fr_FR`).".to_string());
            }
            for locale in &positional {
                eprintln!(
                    "Installing dictionary '{locale}' into {}...",
                    data_dir.display()
                );
                ctx.runtime.block_on(install_hunspell_dictionary_to_dir(
                    &ctx.registry,
                    data_dir,
                    locale,
                ))?;
                println!("Installed hunspell:{locale}");
            }
            Ok(())
        }
        "remove" => {
            if positional.is_empty() {
                return Err("Provide at least one locale to remove.".to_string());
            }
            for locale in &positional {
                remove_hunspell_dictionary_from_dir(&ctx.registry, data_dir, locale)?;
                println!("Removed hunspell:{locale}");
            }
            Ok(())
        }
        "load-custom" => {
            let locale =
                custom_locale.ok_or("`--locale <ID>` is required for `dict load-custom`")?;
            let aff_path = custom_aff.ok_or("`--aff <PATH>` is required for `dict load-custom`")?;
            let dic_path = custom_dic.ok_or("`--dic <PATH>` is required for `dict load-custom`")?;
            install_custom_hunspell_dictionary_to_dir(
                &ctx.registry,
                data_dir,
                &CustomHunspellInstallRequest {
                    locale: locale.clone(),
                    aff_path,
                    dic_path,
                    display_name: custom_display_name,
                    language_tag: custom_lang_tag,
                    pattern: custom_pattern,
                    version: None,
                    license: custom_license,
                },
            )?;
            println!(
                "Installed custom dictionary hunspell:{locale} into {}",
                data_dir.display()
            );
            Ok(())
        }
        other => Err(format!(
            "Unknown `dict` subcommand '{other}': expected list, install, remove, or load-custom."
        )),
    }
}

fn handle_rpc_request(ctx: &ServerContext, req: JsonRpcIncoming) -> Option<JsonRpcResponse> {
    let method = match req.method.as_deref() {
        Some(m) => m,
        None => {
            return req
                .id
                .map(|id| JsonRpcResponse::err(id, -32600, "Invalid Request: missing `method`."));
        }
    };

    // JSON-RPC notifications have no `id` and expect no response.
    let Some(id) = req.id else {
        return None;
    };

    let params = req.params.unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let requested_version = params.get("protocolVersion").and_then(Value::as_str);
            let negotiated = negotiate_protocol_version(requested_version);
            Some(JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "typsastra-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Use Typsastra MCP tools to segment, spellcheck, inspect Unicode/Khmer clusters, check font glyph coverage, manage headless Hunspell/ICU4X dictionaries, and apply grapheme- and Typst-prose-safe edits to `.typ`, `.md`, and `.txt` documents."
                }),
            ))
        }
        "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
        "tools/list" => Some(JsonRpcResponse::ok(id, list_tool_definitions())),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return Some(JsonRpcResponse::err(
                    id,
                    -32602,
                    "Invalid params: missing tool `name`.",
                ));
            };
            let tool_args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result = dispatch_tool_call(ctx, tool_name, &tool_args);
            Some(JsonRpcResponse::ok(id, result))
        }
        "resources/list" => Some(JsonRpcResponse::ok(id, json!({ "resources": [] }))),
        "resources/templates/list" => {
            Some(JsonRpcResponse::ok(id, json!({ "resourceTemplates": [] })))
        }
        "prompts/list" => Some(JsonRpcResponse::ok(id, json!({ "prompts": [] }))),
        other => Some(JsonRpcResponse::err(
            id,
            -32601,
            format!("Method not found: {other}"),
        )),
    }
}

fn run_mcp_stdio(opts: GlobalOptions) -> Result<(), String> {
    let ctx = ServerContext::new(opts.workspace, opts.data_dir, opts.config_dir)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    while let Some((raw, framing)) = read_next_message(&mut reader)? {
        let parsed: Result<JsonRpcIncoming, _> = serde_json::from_str(&raw);
        match parsed {
            Ok(incoming) => {
                if let Some(response) = handle_rpc_request(&ctx, incoming) {
                    write_response(&mut writer, &response, framing)?;
                }
            }
            Err(err) => {
                let err_resp =
                    JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {err}"));
                write_response(&mut writer, &err_resp, framing)?;
            }
        }
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "-h" | "--help" | "help" => {
                print_help();
                return Ok(());
            }
            "-V" | "--version" | "version" => {
                println!("typsastra-mcp {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "dict" => return run_dict_cli(&args[1..]),
            _ => {}
        }
    }

    let mut opts = GlobalOptions::default();
    let mut idx = if args.first().map(String::as_str) == Some("serve") {
        1
    } else {
        0
    };
    while idx < args.len() {
        if parse_global_flag(&args, &mut idx, &mut opts)? {
            idx += 1;
            continue;
        }
        match args[idx].as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("typsastra-mcp {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            unknown => {
                return Err(format!(
                    "Unknown argument '{unknown}'. Run `typsastra-mcp --help` for usage."
                ));
            }
        }
    }

    run_mcp_stdio(opts)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("typsastra-mcp error: {error}");
        std::process::exit(1);
    }
}
