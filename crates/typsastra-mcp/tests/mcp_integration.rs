use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const MCP_BIN: &str = env!("CARGO_BIN_EXE_typsastra-mcp");

struct McpTestClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpTestClient {
    fn spawn(data_dir: &Path, config_dir: &Path, workspace: Option<&Path>) -> Self {
        let mut cmd = Command::new(MCP_BIN);
        cmd.arg("serve")
            .arg("--data-dir")
            .arg(data_dir)
            .arg("--config-dir")
            .arg(config_dir);
        if let Some(ws) = workspace {
            cmd.arg("--workspace").arg(ws);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn typsastra-mcp");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = BufReader::new(child.stdout.take().expect("child stdout"));
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let line = serde_json::to_string(&payload).unwrap();
        writeln!(self.stdin, "{line}").expect("write jsonrpc request");
        self.stdin.flush().expect("flush stdin");

        let mut resp_line = String::new();
        self.stdout
            .read_line(&mut resp_line)
            .expect("read jsonrpc response");
        let parsed: Value = serde_json::from_str(resp_line.trim()).expect("valid jsonrpc json");
        assert_eq!(parsed["id"], json!(id));
        parsed
    }

    fn notify(&mut self, method: &str, params: Value) {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let line = serde_json::to_string(&payload).unwrap();
        writeln!(self.stdin, "{line}").expect("write notification");
        self.stdin.flush().expect("flush notification");
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let resp = self.request(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments
            }),
        );
        assert!(
            resp.get("error").is_none(),
            "unexpected jsonrpc error: {resp}"
        );
        resp["result"].clone()
    }
}

impl Drop for McpTestClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_handshake_and_khmer_typst_analysis_work_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();

    let mut client = McpTestClient::spawn(&data_dir, &config_dir, None);

    let init = client.request(
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "test-suite", "version": "1.0.0" }
        }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(init["result"]["serverInfo"]["name"], "typsastra-mcp");
    client.notify("notifications/initialized", json!({}));

    let tools = client.request("tools/list", json!({}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"segment_text"));
    assert!(tool_names.contains(&"check_language"));
    assert!(tool_names.contains(&"edit_document"));
    assert!(tool_names.contains(&"replace_in_prose"));
    assert!(tool_names.contains(&"normalize_document_unicode"));
    assert!(tool_names.contains(&"manage_dictionaries"));

    // Segment Khmer + English Typst markup while ignoring #code, $math$, and `raw`
    let seg = client.call_tool(
        "segment_text",
        json!({
            "text": "= ភាសាខ្មែរ\nHello #let fakevarname = 1 $x_1 + y_2$ `rawbadword`",
            "content_mode": "typstSource"
        }),
    );
    assert_eq!(seg["isError"], false);
    let structured = &seg["structuredContent"];
    let tokens = structured["tokens"].as_array().unwrap();
    assert!(tokens
        .iter()
        .any(|t| t["sourceText"] == "ភាសា" && t["known"] == true));
    assert!(tokens
        .iter()
        .any(|t| t["sourceText"] == "ខ្មែរ" && t["known"] == true));
    assert!(tokens
        .iter()
        .any(|t| t["sourceText"] == "Hello" && t["known"] == true));
    assert!(!tokens.iter().any(|t| t["sourceText"] == "fakevarname"));
    assert!(!tokens.iter().any(|t| t["sourceText"] == "rawbadword"));

    // Unicode inspection detects ZWSP + Khmer coeng variants
    let unicode = client.call_tool(
        "inspect_unicode_text",
        json!({
            "text": "សេចក្ដី\u{200B}សុខ"
        }),
    );
    assert_eq!(unicode["isError"], false);
    assert_eq!(
        unicode["structuredContent"]["invisibleCharacters"][0]["codepoint"],
        "U+200B"
    );
    assert!(!unicode["structuredContent"]["khmerDiagnostics"]
        .as_array()
        .unwrap()
        .is_empty());

    // Suggest words returns Khmer visual variants / completions
    let suggest = client.call_tool(
        "suggest_words",
        json!({
            "query": "សេចក្ដី"
        }),
    );
    assert_eq!(suggest["isError"], false);
    assert_eq!(suggest["structuredContent"]["provider"], "khmer-segmenter");
    assert_eq!(suggest["structuredContent"]["isKnownWord"], true);
}

#[test]
fn document_edits_preserve_bom_crlf_enforce_grapheme_boundaries_and_replace_khmer_tokens_safely() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let config_dir = temp.path().join("config");
    let workspace = temp.path().join("project");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();

    // Write a CRLF + UTF-8 BOM Typst document containing Khmer compounds & code blocks
    let doc_path = workspace.join("chapter1.typ");
    let initial =
        "\u{FEFF}= សាលា និង សាលារៀន\r\n#let សាលា = \"សាលា\"\r\n$សាលា + x$\r\nHello world.\r\n";
    std::fs::write(&doc_path, initial.as_bytes()).unwrap();

    let mut client = McpTestClient::spawn(&data_dir, &config_dir, Some(&workspace));

    // Read document to capture revision and metadata
    let read_res = client.call_tool(
        "read_document",
        json!({ "path": doc_path.to_string_lossy() }),
    );
    assert_eq!(read_res["isError"], false);
    let rev1 = read_res["structuredContent"]["revision"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(read_res["structuredContent"]["hasBom"], true);
    assert_eq!(read_res["structuredContent"]["lineEnding"], "crlf");

    // Attempting to slice mid-grapheme-cluster inside Khmer `សាលា` (`ស` + `ា` is 1 extended grapheme cluster: cols 3..5; col 4 is mid-cluster!) MUST fail!
    let bad_cluster_edit = client.call_tool(
        "edit_document",
        json!({
            "path": doc_path.to_string_lossy(),
            "expected_revision": rev1,
            "edits": [
                {
                    "start_line": 1,
                    "start_col": 3,
                    "end_line": 1,
                    "end_col": 4,
                    "new_text": "ក"
                }
            ]
        }),
    );
    assert_eq!(bad_cluster_edit["isError"], true);
    assert!(bad_cluster_edit["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("grapheme cluster"));

    // Valid edit_document preserves BOM + CRLF and updates revision
    let good_edit = client.call_tool(
        "edit_document",
        json!({
            "path": doc_path.to_string_lossy(),
            "expected_revision": rev1,
            "edits": [
                {
                    "old_text": "Hello world.",
                    "new_text": "Hello Typsastra."
                }
            ]
        }),
    );
    assert_eq!(good_edit["isError"], false);
    let rev2 = good_edit["structuredContent"]["newRevision"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(rev1, rev2);

    // Stale revision must be rejected
    let stale_edit = client.call_tool(
        "edit_document",
        json!({
            "path": doc_path.to_string_lossy(),
            "expected_revision": rev1,
            "edits": [{ "old_text": "Hello Typsastra.", "new_text": "Stale." }]
        }),
    );
    assert_eq!(stale_edit["isError"], true);

    // `replace_in_prose` with `whole_token: true` replaces standalone Khmer token `សាលា`
    // WITHOUT corrupting compound `សាលារៀន` and WITHOUT touching `#let សាលា` or `$សាលា + x$`!
    let prose_replace = client.call_tool(
        "replace_in_prose",
        json!({
            "path": workspace.to_string_lossy(),
            "query": "សាលា",
            "replacement": "វិទ្យាល័យ",
            "whole_token": true
        }),
    );
    assert_eq!(prose_replace["isError"], false);
    assert_eq!(
        prose_replace["structuredContent"]["totalReplacements"],
        json!(1)
    );

    let on_disk_bytes = std::fs::read(&doc_path).unwrap();
    let on_disk = std::str::from_utf8(&on_disk_bytes).unwrap();
    assert!(on_disk.starts_with('\u{FEFF}'), "UTF-8 BOM preserved");
    assert!(on_disk.contains("\r\n"), "CRLF line endings preserved");
    assert!(on_disk.contains("= វិទ្យាល័យ និង សាលារៀន\r\n"));
    assert!(
        on_disk.contains("#let សាលា = \"សាលា\"\r\n"),
        "Typst code expression untouched"
    );
    assert!(
        on_disk.contains("$សាលា + x$\r\n"),
        "Typst math expression untouched"
    );
    assert!(on_disk.contains("Hello Typsastra.\r\n"));
}

#[test]
fn headless_dictionary_cli_and_mcp_custom_lao_dictionary_work_offline() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let config_dir = temp.path().join("config");
    let dict_src = temp.path().join("dict_src");
    let workspace = temp.path().join("lao_project");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::create_dir_all(&dict_src).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();

    // Create a local offline Lao Hunspell dictionary (.aff + .dic)
    let aff_path = dict_src.join("lo_custom.aff");
    let dic_path = dict_src.join("lo_custom.dic");
    std::fs::write(&aff_path, "SET UTF-8\n").unwrap();
    std::fs::write(&dic_path, "4\nສະບາຍດີ\nພາສາ\nລາວ\nການສຶກສາ\n").unwrap();

    // 1. Install via headless CLI `typsastra-mcp dict load-custom`
    let status = Command::new(MCP_BIN)
        .args([
            "dict",
            "load-custom",
            "--locale",
            "lo_custom",
            "--aff",
            aff_path.to_str().unwrap(),
            "--dic",
            dic_path.to_str().unwrap(),
            "--language-tag",
            "lo-LA",
            "--display-name",
            "Lao (Headless Test)",
            "--license",
            "MIT",
            "--data-dir",
            data_dir.to_str().unwrap(),
        ])
        .status()
        .expect("run dict load-custom");
    assert!(status.success());

    // 2. Verify via `typsastra-mcp dict list --json`
    let list_out = Command::new(MCP_BIN)
        .args([
            "dict",
            "list",
            "--json",
            "--data-dir",
            data_dir.to_str().unwrap(),
        ])
        .output()
        .expect("run dict list");
    assert!(list_out.status.success());
    let list_json: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert!(list_json["activeProviders"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == "hunspell:lo_custom" && p["boundaryMode"] == "icu4x-dictionary"));

    // 3. Spawn MCP server and test Lao segmentation + project lexicon + normalize_document_unicode
    let mut client = McpTestClient::spawn(&data_dir, &config_dir, Some(&workspace));

    let lex_update = client.call_tool(
        "update_project_lexicon",
        json!({
            "workspace_path": workspace.to_string_lossy(),
            "add_terms": [{ "term": "Typsastra", "exact_case": true }],
            "set_script_languages": [{ "script": "Laoo", "language_tag": "lo-LA" }]
        }),
    );
    assert_eq!(lex_update["isError"], false);

    // Segment unspaced Lao prose using the headless custom Lao dictionary + ICU4X segmenter!
    let lao_seg = client.call_tool(
        "segment_text",
        json!({
            "text": "ສະບາຍດີພາສາລາວ",
            "workspace_path": workspace.to_string_lossy()
        }),
    );
    assert_eq!(lao_seg["isError"], false);
    let lao_tokens = lao_seg["structuredContent"]["tokens"].as_array().unwrap();
    assert!(lao_tokens
        .iter()
        .any(|t| t["sourceText"] == "ສະບາຍດີ" && t["known"] == true));
    assert!(lao_tokens
        .iter()
        .any(|t| t["sourceText"] == "ພາສາ" && t["known"] == true));
    assert!(lao_tokens
        .iter()
        .any(|t| t["sourceText"] == "ລາວ" && t["known"] == true));

    // Check terminology casing mismatch ("typsastra" -> suggests "Typsastra")
    let term_check = client.call_tool(
        "check_language",
        json!({
            "text": "Welcome to typsastra.",
            "workspace_path": workspace.to_string_lossy()
        }),
    );
    assert_eq!(term_check["isError"], false);
    let issues = term_check["structuredContent"]["issues"]
        .as_array()
        .unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["kind"], "terminologyCaseMismatch");
    assert_eq!(issues[0]["suggestions"][0], "Typsastra");

    // Test `normalize_document_unicode` collapsing duplicate ZWSP in prose while leaving raw block intact
    let norm_file = workspace.join("notes.typ");
    std::fs::write(&norm_file, "ភាសា\u{200B}\u{200B}ខ្មែរ `\u{200B}\u{200B}`\n").unwrap();
    let norm_res = client.call_tool(
        "normalize_document_unicode",
        json!({
            "path": norm_file.to_string_lossy()
        }),
    );
    assert_eq!(norm_res["isError"], false);
    assert_eq!(norm_res["structuredContent"]["changed"], true);
    let normalized_disk = std::fs::read_to_string(&norm_file).unwrap();
    assert_eq!(normalized_disk, "ភាសា\u{200B}ខ្មែរ `\u{200B}\u{200B}`\n");
}
