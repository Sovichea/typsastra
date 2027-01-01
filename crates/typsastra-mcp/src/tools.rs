use crate::protocol::{tool_error, tool_success};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use typsastra_language_core::diagnostics::{
    check_path_language, check_text_language, content_mode_for_path, inspect_unicode_text,
    segment_text_detailed, SourcePositionIndex,
};
use typsastra_language_core::editing::{
    edit_document, load_editable_document, normalize_document_unicode, replace_in_prose,
    DocumentEditOperation, EditDocumentRequest, NormalizeDocumentRequest, ReplaceInProseRequest,
};
use typsastra_language_core::fonts::check_font_coverage_detailed;
use typsastra_language_core::lexicon::{
    load_project_language_context, update_project_lexicon, AddTerminologyInput,
    ProjectLanguageContext, ScriptLanguageAssignment, UpdateProjectLexiconRequest,
};
use typsastra_language_core::paths::{
    default_typsastra_config_dir, default_typsastra_data_dir, resolve_workspace_root,
};
use typsastra_language_core::{
    install_custom_hunspell_dictionary_to_dir, install_hunspell_dictionary_to_dir,
    list_hunspell_catalog_in_dir, remove_hunspell_dictionary_from_dir, scan_typst_content,
    AnalyzeContentMode, CompletionRequest, CustomHunspellInstallRequest, ScanState,
    SegmentationRegistry, SuggestionRequest,
};

pub struct ServerContext {
    pub registry: SegmentationRegistry,
    pub default_workspace: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub runtime: tokio::runtime::Runtime,
}

impl ServerContext {
    pub fn new(
        default_workspace: Option<PathBuf>,
        explicit_data_dir: Option<PathBuf>,
        explicit_config_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let data_dir = explicit_data_dir.or_else(default_typsastra_data_dir);
        let config_dir = explicit_config_dir.or_else(default_typsastra_config_dir);
        let registry = SegmentationRegistry::new_with_data_dir(data_dir.as_deref())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("Failed to initialize async runtime: {e}"))?;
        Ok(Self {
            registry,
            default_workspace,
            data_dir,
            config_dir,
            runtime,
        })
    }

    fn effective_workspace(
        &self,
        arg_workspace: Option<&str>,
        target_path: Option<&Path>,
    ) -> Option<PathBuf> {
        if let Some(ws) = arg_workspace.map(str::trim).filter(|s| !s.is_empty()) {
            return resolve_workspace_root(Path::new(ws)).or_else(|| Some(PathBuf::from(ws)));
        }
        if let Some(ref pinned) = self.default_workspace {
            return Some(pinned.clone());
        }
        target_path.and_then(resolve_workspace_root)
    }

    fn project_context(
        &self,
        arg_workspace: Option<&str>,
        target_path: Option<&Path>,
    ) -> ProjectLanguageContext {
        let ws = self.effective_workspace(arg_workspace, target_path);
        load_project_language_context(ws.as_deref(), self.config_dir.as_deref())
    }

    /// When `--workspace` was explicitly passed at startup, enforce it as a write-containment root.
    fn enforced_write_root(&self) -> Option<PathBuf> {
        self.default_workspace.clone()
    }
}

pub fn list_tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "list_language_providers",
                "description": "Lists bundled and installed language providers (Khmer deep segmenter, English, Lao ICU4X+Hunspell, and other Hunspell dictionaries), their capabilities, and active workspace script-to-language routing.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_path": { "type": "string", "description": "Optional Typst project root path to inspect `.typsastra` language routing." },
                        "include_uninstalled_catalog": { "type": "boolean", "description": "Include uninstalled catalog dictionaries available for headless installation (default: false)." }
                    }
                }
            },
            {
                "name": "segment_text",
                "description": "Segments complex-script (Khmer, Lao) or multilingual text into word tokens with 1-based line/column spans, known-word status, and a `|`-delimited boundary preview. Automatically ignores Typst code/math/raw/comments in `typstSource` mode.",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "Text or Typst markup to segment." },
                        "content_mode": { "type": "string", "enum": ["typstSource", "plainText"], "description": "Defaults to `typstSource`." },
                        "provider": { "type": "string", "description": "Optional explicit provider ID (e.g. `khmer-segmenter`, `hunspell:en_US`, `hunspell:lo_LA`)." },
                        "workspace_path": { "type": "string", "description": "Optional workspace path for project terminology and script routing." }
                    }
                }
            },
            {
                "name": "check_language",
                "description": "Runs Typst-aware multilingual spellcheck, Khmer cluster normalization checks, and project terminology validation on inline `text` or a file/directory `path`, returning 1-based line/column coordinates and top corrections per issue.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "Inline text or Typst source to check (provide either `text` or `path`)." },
                        "path": { "type": "string", "description": "Path to a `.typ`/`.md`/`.txt` file or project directory to check." },
                        "content_mode": { "type": "string", "enum": ["typstSource", "plainText"], "description": "Content mode; auto-detected from file extension when `path` is used." },
                        "workspace_path": { "type": "string", "description": "Optional workspace root path for `.typsastra` terminology and script routing." },
                        "extra_dictionary": { "type": "array", "items": { "type": "string" }, "description": "Additional accepted words for this check." },
                        "max_suggestions_per_issue": { "type": "integer", "description": "Maximum spelling suggestions returned per unknown word (default: 5)." }
                    }
                }
            },
            {
                "name": "suggest_words",
                "description": "Looks up deterministic spelling corrections, prefix completions, known-word validity, and Khmer visual `coeng` (`្ដ`/`្ត`) variants from Typsastra dictionaries.",
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string", "description": "Word or prefix to check/suggest." },
                        "mode": { "type": "string", "enum": ["corrections", "completions", "both"], "description": "Defaults to `both`." },
                        "provider": { "type": "string", "description": "Optional provider ID; auto-detected from script if omitted." },
                        "limit": { "type": "integer", "description": "Maximum items to return (default: 10, max: 50)." },
                        "workspace_path": { "type": "string" }
                    }
                }
            },
            {
                "name": "inspect_unicode_text",
                "description": "Inspects complex-script codepoints, NFC normalization, invisible format characters (ZWSP, ZWNJ, ZWJ, BOM, bidi controls), Khmer consonant/coeng/vowel cluster ordering, and script runs.",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "String or word to inspect." }
                    }
                }
            },
            {
                "name": "check_font_coverage",
                "description": "Verifies which installed system fonts and `.typsastra` private workspace fonts support all characters in `text`/`path` or a named `script` (e.g. `khmer`, `lao`, `arabic`), and reports exact missing codepoints for candidate families.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "Text whose characters must be covered by the font." },
                        "path": { "type": "string", "description": "Optional `.typ`/text file path whose prose characters will be checked." },
                        "script": { "type": "string", "description": "Optional script name (e.g. `khmer`, `lao`, `thai`, `arabic`, `devanagari`, `hebrew`)." },
                        "candidate_families": { "type": "array", "items": { "type": "string" }, "description": "Specific font family names to diagnose for missing glyphs." },
                        "workspace_path": { "type": "string", "description": "Optional workspace root to include `.typsastra/local.json` private font directories." }
                    }
                }
            },
            {
                "name": "get_project_language_context",
                "description": "Reads `.typsastra` project language configuration: main file, script-to-language mappings, global and per-language terminology rules, personal dictionary words, and private font directories.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_path": { "type": "string", "description": "Typst project root directory." }
                    }
                }
            },
            {
                "name": "read_document",
                "description": "Reads a UTF-8 `.typ`/`.md`/`.txt` document with its SHA-256 `revision` (for concurrency-safe `edit_document` calls), line count, BOM/line-ending style, and optional 1-based line range.",
                "inputSchema": {
                    "type": "object",
                    "required": ["path"],
                    "properties": {
                        "path": { "type": "string", "description": "Path to the text document." },
                        "start_line": { "type": "integer", "description": "Optional 1-based start line (inclusive)." },
                        "end_line": { "type": "integer", "description": "Optional 1-based end line (inclusive)." }
                    }
                }
            },
            {
                "name": "edit_document",
                "description": "Applies atomic, grapheme-cluster-safe edits to a `.typ`, `.md`, or `.txt` document on disk. Rejects edits that slice mid-cluster (e.g. inside Khmer consonant/coeng/vowel sequences), preserves BOM and LF/CRLF line endings, supports `expected_revision` and `dry_run`, and returns unified diff + post-edit language diagnostics on edited lines.",
                "inputSchema": {
                    "type": "object",
                    "required": ["path", "edits"],
                    "properties": {
                        "path": { "type": "string", "description": "Path to the file to modify." },
                        "edits": {
                            "type": "array",
                            "description": "Non-overlapping edits using either `old_text` matching or 1-based (`start_line`, `start_col`, `end_line`, `end_col`) coordinates.",
                            "items": {
                                "type": "object",
                                "required": ["new_text"],
                                "properties": {
                                    "old_text": { "type": "string", "description": "Exact existing text to replace (or verify when line/col range is also set)." },
                                    "new_text": { "type": "string", "description": "Replacement text (use empty string to delete)." },
                                    "start_line": { "type": "integer", "description": "1-based start line (scopes `old_text` search, or start of coordinate edit)." },
                                    "start_col": { "type": "integer", "description": "1-based Unicode character column (inclusive)." },
                                    "end_line": { "type": "integer", "description": "1-based end line (inclusive)." },
                                    "end_col": { "type": "integer", "description": "1-based Unicode character column (exclusive of character at `end_col`, i.e. standard half-open `[start_col, end_col)`)." },
                                    "expected_occurrences": { "type": "integer", "description": "Expected match count for `old_text` (defaults to 1)." },
                                    "replace_all": { "type": "boolean", "description": "Replace all occurrences of `old_text` in the scoped range (default: false)." }
                                }
                            }
                        },
                        "expected_revision": { "type": "string", "description": "Optional SHA-256 revision from `read_document` to guard against concurrent modifications." },
                        "normalize_nfc": { "type": "boolean", "description": "NFC-normalize inserted `new_text` (default: false)." },
                        "dry_run": { "type": "boolean", "description": "Preview diff and post-edit language diagnostics without modifying disk (default: false)." },
                        "workspace_path": { "type": "string", "description": "Optional workspace path for post-edit language diagnostics." }
                    }
                }
            },
            {
                "name": "replace_in_prose",
                "description": "Replaces words or phrases exclusively inside Typst `MarkupText` prose spans across a file or project directory—never touching `#code`, `$math$`, `` `raw` ``, `// comments`, `@citations`, or `#labels`. Set `whole_token: true` for unspaced scripts (Khmer/Lao) so compound words are not partially overwritten.",
                "inputSchema": {
                    "type": "object",
                    "required": ["path", "query", "replacement"],
                    "properties": {
                        "path": { "type": "string", "description": "File or project directory path." },
                        "query": { "type": "string", "description": "Word or text to find inside prose spans." },
                        "replacement": { "type": "string", "description": "Replacement text." },
                        "case_sensitive": { "type": "boolean", "description": "Defaults to `true`." },
                        "whole_token": { "type": "boolean", "description": "Match only complete segmented tokens from `SegmentationRegistry` (recommended `true` for Khmer/Lao words; default `false`)." },
                        "dry_run": { "type": "boolean", "description": "Preview diffs without writing to disk (default: false)." },
                        "workspace_path": { "type": "string" }
                    }
                }
            },
            {
                "name": "normalize_document_unicode",
                "description": "Normalizes Unicode encoding across prose spans of a document (skipping Typst code/math/raw/comments): NFC normalization, optional canonical Khmer cluster reordering, mid-file BOM removal, and duplicate ZWSP collapsing.",
                "inputSchema": {
                    "type": "object",
                    "required": ["path"],
                    "properties": {
                        "path": { "type": "string", "description": "Target file path." },
                        "apply_nfc": { "type": "boolean", "description": "Apply Unicode NFC normalization to prose spans (default: true)." },
                        "normalize_khmer_clusters": { "type": "boolean", "description": "Reorder Khmer consonant/coeng/shifter/vowel clusters into canonical order (default: false)." },
                        "strip_body_bom": { "type": "boolean", "description": "Strip stray `U+FEFF` inside document prose (default: true)." },
                        "collapse_duplicate_zwsp": { "type": "boolean", "description": "Collapse consecutive `U+200B` ZWSP characters into one (default: true)." },
                        "dry_run": { "type": "boolean", "description": "Preview diff without modifying disk (default: false)." }
                    }
                }
            },
            {
                "name": "update_project_lexicon",
                "description": "Atomically updates `.typsastra/terminology.txt`, `.typsastra/user_dict.txt`, and/or `.typsastra/config.json` (`scriptLanguages`) for a project.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "workspace_path": { "type": "string", "description": "Project workspace root (required unless server started with `--workspace`)." },
                        "add_terms": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "required": ["term"],
                                "properties": {
                                    "term": { "type": "string" },
                                    "exact_case": { "type": "boolean", "description": "Defaults to `true`." },
                                    "language_family": { "type": "string", "description": "Optional ISO language family (e.g. `km`, `en`, `fr`, `lo`) or omit for global." }
                                }
                            }
                        },
                        "remove_terms": { "type": "array", "items": { "type": "string" } },
                        "add_user_words": { "type": "array", "items": { "type": "string" } },
                        "remove_user_words": { "type": "array", "items": { "type": "string" } },
                        "set_script_languages": {
                            "type": "array",
                            "description": "Optional ISO 15924 script-to-language mappings (e.g. `[{\"script\": \"Latn\", \"language_tag\": \"fr-FR\"}, {\"script\": \"Laoo\", \"language_tag\": \"lo-LA\"}]`).",
                            "items": {
                                "type": "object",
                                "required": ["script", "language_tag"],
                                "properties": {
                                    "script": { "type": "string" },
                                    "language_tag": { "type": "string" }
                                }
                            }
                        }
                    }
                }
            },
            {
                "name": "manage_dictionaries",
                "description": "Headlessly lists, downloads/installs (with SHA-256 verification), removes, or loads custom local `.aff`/`.dic` Hunspell dictionaries (including Lao `lo_LA` with ICU4X segmentation) and hot-reloads the language registry.",
                "inputSchema": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "install", "remove", "install_custom"] },
                        "locale": { "type": "string", "description": "Catalog locale (e.g. `lo_LA`, `th_TH`, `ar`, `fr_FR`, `vi_VN`) or custom locale identifier." },
                        "aff_path": { "type": "string", "description": "Local `.aff` path when `action` is `install_custom`." },
                        "dic_path": { "type": "string", "description": "Local `.dic` path when `action` is `install_custom`." },
                        "language_tag": { "type": "string", "description": "BCP-47 tag (e.g. `lo-LA`, `fr-FR`) for `install_custom`." },
                        "display_name": { "type": "string", "description": "Display name for `install_custom`." },
                        "pattern": { "type": "string", "description": "Optional token regex override for `install_custom`." },
                        "license": { "type": "string", "description": "SPDX license or attribution for `install_custom` (default: `LicenseRef-User-Provided`)." }
                    }
                }
            }
        ]
    })
}

fn parse_content_mode(
    val: Option<&str>,
    fallback: AnalyzeContentMode,
) -> Result<AnalyzeContentMode, String> {
    match val {
        None => Ok(fallback),
        Some("typstSource") => Ok(AnalyzeContentMode::TypstSource),
        Some("plainText") => Ok(AnalyzeContentMode::PlainText),
        Some(other) => Err(format!(
            "Invalid `content_mode` '{other}': expected 'typstSource' or 'plainText'."
        )),
    }
}

pub fn dispatch_tool_call(ctx: &ServerContext, name: &str, args: &Value) -> Value {
    match execute_tool(ctx, name, args) {
        Ok(result) => result,
        Err(err) => tool_error(err),
    }
}

fn execute_tool(ctx: &ServerContext, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "list_language_providers" => {
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let include_uninstalled = args
                .get("include_uninstalled_catalog")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let active = ctx.registry.provider_capabilities()?;
            let proj = ctx.project_context(ws_arg, None);
            let catalog = if include_uninstalled {
                Some(list_hunspell_catalog_in_dir(ctx.data_dir.as_deref()))
            } else {
                None
            };
            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct ProvidersPayload {
                data_directory: Option<String>,
                active_providers: Vec<typsastra_language_core::ProviderCapabilities>,
                workspace_script_languages: Vec<ScriptLanguageAssignment>,
                loaded_terminology_count: usize,
                loaded_user_dictionary_count: usize,
                #[serde(skip_serializing_if = "Option::is_none")]
                hunspell_catalog: Option<Vec<typsastra_language_core::HunspellCatalogEntry>>,
            }
            Ok(tool_success(&ProvidersPayload {
                data_directory: ctx
                    .data_dir
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
                active_providers: active,
                workspace_script_languages: proj.script_languages,
                loaded_terminology_count: proj.global_terminology.len()
                    + proj.language_terminology.len(),
                loaded_user_dictionary_count: proj.user_dictionary.len(),
                hunspell_catalog: catalog,
            }))
        }

        "segment_text" => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "`text` is required.".to_string())?;
            let mode = parse_content_mode(
                args.get("content_mode").and_then(Value::as_str),
                AnalyzeContentMode::TypstSource,
            )?;
            let provider = args
                .get("provider")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let proj = ctx.project_context(ws_arg, None);
            let report = segment_text_detailed(&ctx.registry, text, mode, provider, &proj)?;
            Ok(tool_success(&report))
        }

        "check_language" => {
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let max_suggestions = args
                .get("max_suggestions_per_issue")
                .and_then(Value::as_u64)
                .unwrap_or(5) as usize;
            let extra_dictionary: Vec<String> = args
                .get("extra_dictionary")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();

            if let Some(path_str) = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let target_path = PathBuf::from(path_str);
                let explicit_mode = match args.get("content_mode").and_then(Value::as_str) {
                    Some(raw) => Some(parse_content_mode(
                        Some(raw),
                        AnalyzeContentMode::TypstSource,
                    )?),
                    None => None,
                };
                let proj = ctx.project_context(ws_arg, Some(&target_path));
                let report = check_path_language(
                    &ctx.registry,
                    &target_path,
                    explicit_mode,
                    &proj,
                    &extra_dictionary,
                    max_suggestions,
                )?;
                Ok(tool_success(&report))
            } else if let Some(text) = args.get("text").and_then(Value::as_str) {
                let mode = parse_content_mode(
                    args.get("content_mode").and_then(Value::as_str),
                    AnalyzeContentMode::TypstSource,
                )?;
                let proj = ctx.project_context(ws_arg, None);
                let report = check_text_language(
                    &ctx.registry,
                    text,
                    None,
                    mode,
                    &proj,
                    &extra_dictionary,
                    max_suggestions,
                )?;
                Ok(tool_success(&report))
            } else {
                Err("Provide either `text` or `path` to `check_language`.".to_string())
            }
        }

        "suggest_words" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "`query` must be a non-empty word or prefix.".to_string())?;
            let mode = args.get("mode").and_then(Value::as_str).unwrap_or("both");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .min(50) as usize;
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let proj = ctx.project_context(ws_arg, None);

            let provider_id = match args
                .get("provider")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(explicit) => explicit.to_string(),
                None => ctx
                    .registry
                    .detect_provider_for_text(query)?
                    .ok_or_else(|| {
                        format!(
                            "No installed language provider matched query '{query}'. Pass `provider` explicitly or install a dictionary via `manage_dictionaries`."
                        )
                    })?,
            };

            let is_known = ctx.registry.is_known_word(&provider_id, query)?;
            let corrections = if matches!(mode, "corrections" | "both") {
                ctx.registry
                    .suggestions_for(&SuggestionRequest {
                        provider: provider_id.clone(),
                        word: query.to_string(),
                        limit,
                    })?
                    .suggestions
            } else {
                Vec::new()
            };
            let completions = if matches!(mode, "completions" | "both") {
                ctx.registry
                    .complete_word(&CompletionRequest {
                        provider: provider_id.clone(),
                        text: query.to_string(),
                        cursor_utf16: query.encode_utf16().count(),
                        limit,
                        user_dictionary: proj.user_dictionary,
                    })?
                    .map(|res| res.options)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };

            let khmer_variants = inspect_unicode_text(query)
                .khmer_diagnostics
                .into_iter()
                .flat_map(|d| d.coeng_da_ta_variants)
                .collect::<Vec<_>>();

            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct SuggestPayload {
                query: String,
                provider: String,
                is_known_word: bool,
                corrections: Vec<String>,
                completions: Vec<String>,
                #[serde(skip_serializing_if = "Vec::is_empty")]
                khmer_coeng_variants: Vec<String>,
            }
            Ok(tool_success(&SuggestPayload {
                query: query.to_string(),
                provider: provider_id,
                is_known_word: is_known,
                corrections,
                completions,
                khmer_coeng_variants: khmer_variants,
            }))
        }

        "inspect_unicode_text" => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "`text` is required.".to_string())?;
            Ok(tool_success(&inspect_unicode_text(text)))
        }

        "check_font_coverage" => {
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let path_opt = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let proj = ctx.project_context(ws_arg, path_opt.as_deref());

            let extracted_from_path = if let Some(ref file_path) = path_opt {
                let raw = std::fs::read_to_string(file_path)
                    .map_err(|e| format!("Failed to read {}: {e}", file_path.display()))?;
                if content_mode_for_path(file_path) == AnalyzeContentMode::TypstSource {
                    let mut prose = String::new();
                    for (state, from, to, _) in scan_typst_content(&raw) {
                        if state == ScanState::MarkupText && from < to {
                            prose.push_str(&raw[from..to]);
                        }
                    }
                    Some(prose)
                } else {
                    Some(raw)
                }
            } else {
                None
            };

            let combined_text = match (
                args.get("text").and_then(Value::as_str),
                extracted_from_path,
            ) {
                (Some(inline), Some(from_file)) => Some(format!("{inline}{from_file}")),
                (Some(inline), None) => Some(inline.to_string()),
                (None, Some(from_file)) => Some(from_file),
                (None, None) => None,
            };

            let script = args
                .get("script")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let candidates: Vec<String> = args
                .get("candidate_families")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();

            let report = check_font_coverage_detailed(
                combined_text.as_deref(),
                script,
                &candidates,
                &proj.private_font_directories,
            )?;
            Ok(tool_success(&report))
        }

        "get_project_language_context" => {
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let proj = ctx.project_context(ws_arg, None);
            Ok(tool_success(&proj))
        }

        "read_document" => {
            let path_str = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "`path` is required.".to_string())?;
            let doc =
                load_editable_document(Path::new(path_str), ctx.enforced_write_root().as_deref())?;
            let total_lines = doc.text.split('\n').count();
            let start_line = args
                .get("start_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(1);
            let end_line = args
                .get("end_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(total_lines);
            let index = SourcePositionIndex::new(&doc.text);
            let (from, to) = index.line_range_bytes(start_line, end_line)?;

            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct ReadDocPayload {
                path: String,
                revision: String,
                total_lines: usize,
                start_line: usize,
                end_line: usize,
                has_bom: bool,
                line_ending: typsastra_language_core::editing::LineEndingStyle,
                content: String,
            }
            Ok(tool_success(&ReadDocPayload {
                path: doc.canonical_path.to_string_lossy().replace('\\', "/"),
                revision: doc.revision,
                total_lines,
                start_line,
                end_line,
                has_bom: doc.has_bom,
                line_ending: doc.line_ending,
                content: doc.text[from..to].to_string(),
            }))
        }

        "edit_document" => {
            let path_str = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "`path` is required.".to_string())?;
            let edits_val = args
                .get("edits")
                .and_then(Value::as_array)
                .ok_or_else(|| "`edits` array is required.".to_string())?;

            let mut edits = Vec::with_capacity(edits_val.len());
            for item in edits_val {
                let new_text = item
                    .get("new_text")
                    .or_else(|| item.get("newText"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Each edit item requires a string `new_text`.".to_string())?
                    .to_string();
                let old_text = item
                    .get("old_text")
                    .or_else(|| item.get("oldText"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let start_line = item
                    .get("start_line")
                    .or_else(|| item.get("startLine"))
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let start_col = item
                    .get("start_col")
                    .or_else(|| item.get("startCol"))
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let end_line = item
                    .get("end_line")
                    .or_else(|| item.get("endLine"))
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let end_col = item
                    .get("end_col")
                    .or_else(|| item.get("endCol"))
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let expected_occurrences = item
                    .get("expected_occurrences")
                    .or_else(|| item.get("expectedOccurrences"))
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let replace_all = item
                    .get("replace_all")
                    .or_else(|| item.get("replaceAll"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                edits.push(DocumentEditOperation {
                    old_text,
                    new_text,
                    start_line,
                    start_col,
                    end_line,
                    end_col,
                    expected_occurrences,
                    replace_all,
                });
            }

            let target = PathBuf::from(path_str);
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let proj = ctx.project_context(ws_arg, Some(&target));
            let result = edit_document(
                &ctx.registry,
                &proj,
                &EditDocumentRequest {
                    path: target,
                    allowed_workspace_root: ctx.enforced_write_root(),
                    edits,
                    expected_revision: args
                        .get("expected_revision")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    normalize_nfc: args
                        .get("normalize_nfc")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    dry_run: args
                        .get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
            )?;
            Ok(tool_success(&result))
        }

        "replace_in_prose" => {
            let path_str = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "`path` is required.".to_string())?;
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or_else(|| "`query` is required.".to_string())?
                .to_string();
            let replacement = args
                .get("replacement")
                .and_then(Value::as_str)
                .ok_or_else(|| "`replacement` is required.".to_string())?
                .to_string();
            let target = PathBuf::from(path_str);
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let proj = ctx.project_context(ws_arg, Some(&target));

            let result = replace_in_prose(
                &ctx.registry,
                &proj,
                &ReplaceInProseRequest {
                    path: target,
                    allowed_workspace_root: ctx.enforced_write_root(),
                    query,
                    replacement,
                    case_sensitive: args
                        .get("case_sensitive")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    whole_token: args
                        .get("whole_token")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    dry_run: args
                        .get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
            )?;
            Ok(tool_success(&result))
        }

        "normalize_document_unicode" => {
            let path_str = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "`path` is required.".to_string())?;
            let result = normalize_document_unicode(&NormalizeDocumentRequest {
                path: PathBuf::from(path_str),
                allowed_workspace_root: ctx.enforced_write_root(),
                apply_nfc: args
                    .get("apply_nfc")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                normalize_khmer_clusters: args
                    .get("normalize_khmer_clusters")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                strip_body_bom: args
                    .get("strip_body_bom")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                collapse_duplicate_zwsp: args
                    .get("collapse_duplicate_zwsp")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                dry_run: args
                    .get("dry_run")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })?;
            Ok(tool_success(&result))
        }

        "update_project_lexicon" => {
            let ws_arg = args.get("workspace_path").and_then(Value::as_str);
            let workspace_root = ctx.effective_workspace(ws_arg, None).ok_or_else(|| {
                "Provide `workspace_path` (or start server with `--workspace`).".to_string()
            })?;
            if let Some(enforced) = ctx.enforced_write_root() {
                typsastra_language_core::editing::validate_path_within_workspace(
                    &workspace_root,
                    Some(&enforced),
                )?;
            }

            let add_terms = args
                .get("add_terms")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            Some(AddTerminologyInput {
                                term: item.get("term")?.as_str()?.to_string(),
                                exact_case: item
                                    .get("exact_case")
                                    .or_else(|| item.get("exactCase"))
                                    .and_then(Value::as_bool),
                                language_family: item
                                    .get("language_family")
                                    .or_else(|| item.get("languageFamily"))
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            let str_vec = |key: &str| -> Vec<String> {
                args.get(key)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default()
            };

            let set_script_languages = args
                .get("set_script_languages")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            Some(ScriptLanguageAssignment {
                                script: item.get("script")?.as_str()?.to_string(),
                                language_tag: item
                                    .get("language_tag")
                                    .or_else(|| item.get("languageTag"))?
                                    .as_str()?
                                    .to_string(),
                            })
                        })
                        .collect()
                });

            let updated = update_project_lexicon(
                &workspace_root,
                ctx.config_dir.as_deref(),
                &UpdateProjectLexiconRequest {
                    add_terms,
                    remove_terms: str_vec("remove_terms"),
                    add_user_words: str_vec("add_user_words"),
                    remove_user_words: str_vec("remove_user_words"),
                    set_script_languages,
                },
            )?;
            Ok(tool_success(&updated))
        }

        "manage_dictionaries" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| "`action` is required.".to_string())?;
            let data_dir = ctx.data_dir.as_deref().ok_or_else(|| {
                "No data directory configured. Set `--data-dir` or `TYPSASTRA_DATA_DIR`."
                    .to_string()
            })?;

            match action {
                "list" => {
                    let catalog = list_hunspell_catalog_in_dir(Some(data_dir));
                    let active = ctx.registry.provider_capabilities()?;
                    Ok(tool_success(&json!({
                        "dataDirectory": data_dir.to_string_lossy(),
                        "activeProviders": active,
                        "catalog": catalog
                    })))
                }
                "install" => {
                    let locale = args
                        .get("locale")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| "`locale` is required for `action: \"install\"`.".to_string())?;
                    let active = ctx.runtime.block_on(install_hunspell_dictionary_to_dir(
                        &ctx.registry,
                        data_dir,
                        locale,
                    ))?;
                    Ok(tool_success(&json!({
                        "installedLocale": locale,
                        "dataDirectory": data_dir.to_string_lossy(),
                        "activeProviders": active
                    })))
                }
                "remove" => {
                    let locale = args
                        .get("locale")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| "`locale` is required for `action: \"remove\"`.".to_string())?;
                    let active =
                        remove_hunspell_dictionary_from_dir(&ctx.registry, data_dir, locale)?;
                    Ok(tool_success(&json!({
                        "removedLocale": locale,
                        "activeProviders": active
                    })))
                }
                "install_custom" => {
                    let locale = args
                        .get("locale")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| "`locale` is required for `install_custom`.".to_string())?;
                    let aff_path = args
                        .get("aff_path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "`aff_path` is required for `install_custom`.".to_string())?;
                    let dic_path = args
                        .get("dic_path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "`dic_path` is required for `install_custom`.".to_string())?;
                    let active = install_custom_hunspell_dictionary_to_dir(
                        &ctx.registry,
                        data_dir,
                        &CustomHunspellInstallRequest {
                            locale: locale.to_string(),
                            aff_path: PathBuf::from(aff_path),
                            dic_path: PathBuf::from(dic_path),
                            display_name: args
                                .get("display_name")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            language_tag: args
                                .get("language_tag")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            pattern: args
                                .get("pattern")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            version: args
                                .get("version")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            license: args
                                .get("license")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        },
                    )?;
                    Ok(tool_success(&json!({
                        "installedCustomLocale": locale,
                        "dataDirectory": data_dir.to_string_lossy(),
                        "activeProviders": active
                    })))
                }
                other => Err(format!(
                    "Unknown `manage_dictionaries` action '{other}': expected list, install, remove, or install_custom."
                )),
            }
        }

        other => Err(format!("Unknown MCP tool '{other}'.")),
    }
}
