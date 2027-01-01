use crate::provider::{AnalyzeChunk, AnalyzeContentMode, ProviderCapabilities};
use crate::scanner::{scan_typst_content, ScanState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const USER_DICTIONARY_FILE: &str = "user_dict.txt";
pub const TERMINOLOGY_FILE: &str = "terminology.txt";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminologyEntry {
    pub term: String,
    pub exact_case: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageTerminologyEntry {
    pub term: String,
    pub exact_case: bool,
    pub language_family: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminologyFileContents {
    pub global: Vec<TerminologyEntry>,
    pub language: Vec<LanguageTerminologyEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptLanguageAssignment {
    pub script: String,
    pub language_tag: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLanguageContext {
    pub workspace_root: Option<String>,
    pub main_file: Option<String>,
    pub script_languages: Vec<ScriptLanguageAssignment>,
    pub user_dictionary: Vec<String>,
    pub global_terminology: Vec<TerminologyEntry>,
    pub language_terminology: Vec<LanguageTerminologyEntry>,
    pub private_font_directories: Vec<PathBuf>,
}

pub fn parse_user_dictionary(text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn format_user_dictionary(words: &[String]) -> String {
    let mut seen = BTreeSet::new();
    let mut unique = Vec::new();
    for word in words {
        let trimmed = word.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            unique.push(trimmed.to_string());
        }
    }
    if unique.is_empty() {
        String::new()
    } else {
        format!("{}\n", unique.join("\n"))
    }
}

pub fn parse_terminology(text: &str) -> TerminologyFileContents {
    let mut global = Vec::<TerminologyEntry>::new();
    let mut global_keys = BTreeSet::<String>::new();
    let mut language = Vec::<LanguageTerminologyEntry>::new();
    let mut language_keys = BTreeSet::<String>::new();
    let mut current_family: Option<String> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            if section.is_empty() || section.eq_ignore_ascii_case("global") {
                current_family = None;
            } else {
                current_family = Some(section.to_string());
            }
            continue;
        }
        let exact_case = !line.starts_with('~');
        let term = if exact_case { line } else { &line[1..] }.trim();
        if term.is_empty() {
            continue;
        }
        let key = format!("{}:{term}", if exact_case { "exact" } else { "fold" });
        if let Some(ref family) = current_family {
            let scoped_key = format!("{family}:{key}");
            if language_keys.insert(scoped_key) {
                language.push(LanguageTerminologyEntry {
                    term: term.to_string(),
                    exact_case,
                    language_family: family.clone(),
                });
            }
        } else if global_keys.insert(key) {
            global.push(TerminologyEntry {
                term: term.to_string(),
                exact_case,
            });
        }
    }

    TerminologyFileContents { global, language }
}

pub fn format_terminology(
    global: &[TerminologyEntry],
    language: &[LanguageTerminologyEntry],
) -> String {
    let mut lines: Vec<String> = global
        .iter()
        .map(|entry| format!("{}{}", if entry.exact_case { "" } else { "~" }, entry.term))
        .collect();

    let mut families: BTreeSet<String> = language
        .iter()
        .map(|entry| entry.language_family.clone())
        .collect();
    for family in std::mem::take(&mut families) {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(format!("[{family}]"));
        for entry in language
            .iter()
            .filter(|entry| entry.language_family == family)
        {
            lines.push(format!(
                "{}{}",
                if entry.exact_case { "" } else { "~" },
                entry.term
            ));
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

fn is_safe_relative_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path.is_relative()
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}

pub fn load_project_language_context(
    workspace_root: Option<&Path>,
    config_dir: Option<&Path>,
) -> ProjectLanguageContext {
    let mut ctx = ProjectLanguageContext::default();
    let mut user_dict_seen = BTreeSet::new();
    let mut global_term_seen = BTreeSet::new();
    let mut lang_term_seen = BTreeSet::new();
    let mut font_dirs = Vec::<PathBuf>::new();

    if let Some(cfg_dir) = config_dir {
        if let Ok(text) = std::fs::read_to_string(cfg_dir.join(USER_DICTIONARY_FILE)) {
            for word in parse_user_dictionary(&text) {
                if user_dict_seen.insert(word.clone()) {
                    ctx.user_dictionary.push(word);
                }
            }
        }
        if let Ok(text) = std::fs::read_to_string(cfg_dir.join(TERMINOLOGY_FILE)) {
            let parsed = parse_terminology(&text);
            for item in parsed.global {
                let key = format!("{}:{}", item.exact_case, item.term);
                if global_term_seen.insert(key) {
                    ctx.global_terminology.push(item);
                }
            }
            for item in parsed.language {
                let key = format!("{}:{}:{}", item.language_family, item.exact_case, item.term);
                if lang_term_seen.insert(key) {
                    ctx.language_terminology.push(item);
                }
            }
        }
        if let Ok(text) = std::fs::read_to_string(cfg_dir.join("settings.json")) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(arr) = json
                    .pointer("/fonts/privateDirectories")
                    .and_then(|v| v.as_array())
                {
                    for val in arr.iter().filter_map(|v| v.as_str()).map(str::trim) {
                        let candidate = PathBuf::from(val);
                        if candidate.is_absolute()
                            && candidate.is_dir()
                            && !font_dirs.contains(&candidate)
                        {
                            font_dirs.push(candidate);
                        }
                    }
                }
            }
        }
    }

    if let Some(root) = workspace_root {
        ctx.workspace_root = Some(root.to_string_lossy().to_string());
        let meta_dir = root.join(".typsastra");
        if meta_dir.is_dir() {
            if let Ok(text) = std::fs::read_to_string(meta_dir.join("config.json")) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    ctx.main_file = json
                        .get("mainFile")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    if let Some(arr) = json.get("scriptLanguages").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let (Some(script), Some(language_tag)) = (
                                item.get("script").and_then(|v| v.as_str()),
                                item.get("languageTag").and_then(|v| v.as_str()),
                            ) {
                                ctx.script_languages.push(ScriptLanguageAssignment {
                                    script: script.to_string(),
                                    language_tag: language_tag.to_string(),
                                });
                            }
                        }
                    }
                    if let Some(arr) = json.get("terminology").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(term) = item.get("term").and_then(|v| v.as_str()) {
                                let exact_case = item
                                    .get("exactCase")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(true);
                                let key = format!("{exact_case}:{term}");
                                if global_term_seen.insert(key) {
                                    ctx.global_terminology.push(TerminologyEntry {
                                        term: term.to_string(),
                                        exact_case,
                                    });
                                }
                            }
                        }
                    }
                }
            } else if let Ok(text) = std::fs::read_to_string(meta_dir.join("project.json")) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    ctx.main_file = json
                        .pointer("/project/main")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                }
            }

            if let Ok(text) = std::fs::read_to_string(meta_dir.join(TERMINOLOGY_FILE)) {
                let parsed = parse_terminology(&text);
                for item in parsed.global {
                    let key = format!("{}:{}", item.exact_case, item.term);
                    if global_term_seen.insert(key) {
                        ctx.global_terminology.push(item);
                    }
                }
                for item in parsed.language {
                    let key = format!("{}:{}:{}", item.language_family, item.exact_case, item.term);
                    if lang_term_seen.insert(key) {
                        ctx.language_terminology.push(item);
                    }
                }
            }

            if let Ok(text) = std::fs::read_to_string(meta_dir.join(USER_DICTIONARY_FILE)) {
                for word in parse_user_dictionary(&text) {
                    if user_dict_seen.insert(word.clone()) {
                        ctx.user_dictionary.push(word);
                    }
                }
            }

            if let Ok(text) = std::fs::read_to_string(meta_dir.join("local.json")) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(arr) = json
                        .get("privateFontDirectories")
                        .and_then(|v| v.as_array())
                    {
                        for val in arr.iter().filter_map(|v| v.as_str()).map(str::trim) {
                            let candidate = PathBuf::from(val);
                            let resolved = if candidate.is_absolute() {
                                Some(candidate)
                            } else if is_safe_relative_path(&candidate) {
                                Some(root.join(candidate))
                            } else {
                                None
                            };
                            if let Some(dir) = resolved {
                                if dir.is_dir() && !font_dirs.contains(&dir) {
                                    font_dirs.insert(0, dir);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Merge terminology terms into `user_dictionary` so Khmer user-dictionary
    // re-segmentation also treats multi-cluster terminology words as known units.
    for term in &ctx.global_terminology {
        if user_dict_seen.insert(term.term.clone()) {
            ctx.user_dictionary.push(term.term.clone());
        }
    }
    for term in &ctx.language_terminology {
        if user_dict_seen.insert(term.term.clone()) {
            ctx.user_dictionary.push(term.term.clone());
        }
    }

    ctx.private_font_directories = font_dirs;
    ctx
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddTerminologyInput {
    pub term: String,
    pub exact_case: Option<bool>,
    pub language_family: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectLexiconRequest {
    pub add_terms: Vec<AddTerminologyInput>,
    pub remove_terms: Vec<String>,
    pub add_user_words: Vec<String>,
    pub remove_user_words: Vec<String>,
    pub set_script_languages: Option<Vec<ScriptLanguageAssignment>>,
}

fn write_text_atomically(path: &Path, contents: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("Cannot resolve parent directory of {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("Failed to create {}: {error}", parent.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|error| {
        format!(
            "Failed to create temp file in {}: {error}",
            parent.display()
        )
    })?;
    temp.write_all(contents.as_bytes())
        .map_err(|error| format!("Failed to write temp file: {error}"))?;
    temp.persist(path)
        .map_err(|error| format!("Failed to persist {}: {}", path.display(), error.error))?;
    Ok(())
}

pub fn update_project_lexicon(
    workspace_root: &Path,
    config_dir: Option<&Path>,
    request: &UpdateProjectLexiconRequest,
) -> Result<ProjectLanguageContext, String> {
    if !workspace_root.is_dir() {
        return Err(format!(
            "Workspace root does not exist or is not a directory: {}",
            workspace_root.display()
        ));
    }
    let meta_dir = workspace_root.join(".typsastra");
    std::fs::create_dir_all(&meta_dir)
        .map_err(|error| format!("Failed to create {}: {error}", meta_dir.display()))?;

    if !request.add_terms.is_empty() || !request.remove_terms.is_empty() {
        let term_path = meta_dir.join(TERMINOLOGY_FILE);
        let existing = std::fs::read_to_string(&term_path).unwrap_or_default();
        let mut parsed = parse_terminology(&existing);

        if !request.remove_terms.is_empty() {
            let removals: BTreeSet<String> = request
                .remove_terms
                .iter()
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect();
            parsed
                .global
                .retain(|entry| !removals.contains(&entry.term));
            parsed
                .language
                .retain(|entry| !removals.contains(&entry.term));
        }

        for input in &request.add_terms {
            let term = input.term.trim();
            if term.is_empty() {
                continue;
            }
            let exact_case = input.exact_case.unwrap_or(true);
            if let Some(family) = input
                .language_family
                .as_deref()
                .map(str::trim)
                .filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("global"))
            {
                parsed.language.retain(|entry| {
                    !(entry.language_family.eq_ignore_ascii_case(family) && entry.term == term)
                });
                parsed.language.push(LanguageTerminologyEntry {
                    term: term.to_string(),
                    exact_case,
                    language_family: family.to_string(),
                });
            } else {
                parsed.global.retain(|entry| entry.term != term);
                parsed.global.push(TerminologyEntry {
                    term: term.to_string(),
                    exact_case,
                });
            }
        }

        let formatted = format_terminology(&parsed.global, &parsed.language);
        write_text_atomically(&term_path, &formatted)?;
    }

    if !request.add_user_words.is_empty() || !request.remove_user_words.is_empty() {
        let dict_path = meta_dir.join(USER_DICTIONARY_FILE);
        let existing = std::fs::read_to_string(&dict_path).unwrap_or_default();
        let mut words = parse_user_dictionary(&existing);
        if !request.remove_user_words.is_empty() {
            let removals: BTreeSet<String> = request
                .remove_user_words
                .iter()
                .map(|w| w.trim().to_string())
                .collect();
            words.retain(|w| !removals.contains(w));
        }
        for word in &request.add_user_words {
            let trimmed = word.trim();
            if !trimmed.is_empty() && !words.iter().any(|existing| existing == trimmed) {
                words.push(trimmed.to_string());
            }
        }
        let formatted = format_user_dictionary(&words);
        write_text_atomically(&dict_path, &formatted)?;
    }

    if let Some(ref assignments) = request.set_script_languages {
        let config_path = meta_dir.join("config.json");
        let mut config_json = std::fs::read_to_string(&config_path)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or_else(|| {
                serde_json::json!({
                    "schemaVersion": 2,
                    "mainFile": null,
                    "recommendedToolchain": null,
                    "terminology": [],
                    "scriptLanguages": [],
                    "tables": []
                })
            });
        if let Some(obj) = config_json.as_object_mut() {
            obj.insert(
                "scriptLanguages".to_string(),
                serde_json::to_value(assignments)
                    .map_err(|e| format!("Failed to serialize scriptLanguages: {e}"))?,
            );
        }
        let serialized = serde_json::to_string_pretty(&config_json)
            .map_err(|e| format!("Failed to serialize config.json: {e}"))?;
        write_text_atomically(&config_path, &format!("{serialized}\n"))?;
    }

    Ok(load_project_language_context(
        Some(workspace_root),
        config_dir,
    ))
}

pub fn iso15924_script_for_char(ch: char) -> &'static str {
    match ch as u32 {
        0x1780..=0x17FF | 0x19E0..=0x19FF => "Khmr",
        0x0E80..=0x0EFF => "Laoo",
        0x0E00..=0x0E7F => "Thai",
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF => "Arab",
        0x0590..=0x05FF => "Hebr",
        0x0900..=0x097F => "Deva",
        0x0980..=0x09FF => "Beng",
        0x0A00..=0x0A7F => "Guru",
        0x0A80..=0x0AFF => "Gujr",
        0x0B80..=0x0BFF => "Taml",
        0x0C00..=0x0C7F => "Telu",
        0x0C80..=0x0CFF => "Knda",
        0x0D00..=0x0D7F => "Mlym",
        0x0D80..=0x0DFF => "Sinh",
        0x0F00..=0x0FFF => "Tibt",
        0x1000..=0x109F => "Mymr",
        0x0400..=0x052F => "Cyrl",
        0x0370..=0x03FF => "Grek",
        0x0530..=0x058F => "Armn",
        0x10A0..=0x10FF => "Geor",
        0x1200..=0x137F => "Ethi",
        0x4E00..=0x9FFF | 0x3400..=0x4DBF => "Hani",
        0x3040..=0x309F => "Hira",
        0x30A0..=0x30FF => "Kata",
        0xAC00..=0xD7AF | 0x1100..=0x11FF => "Hang",
        _ if ch.is_ascii_alphabetic()
            || ('\u{00C0}'..='\u{024F}').contains(&ch)
            || ('\u{1E00}'..='\u{1EFF}').contains(&ch) =>
        {
            "Latn"
        }
        _ => "Zyyy",
    }
}

fn same_language_tag(left: &str, right: &str) -> bool {
    left.replace('_', "-")
        .eq_ignore_ascii_case(&right.replace('_', "-"))
        || left
            .split(['-', '_'])
            .next()
            .zip(right.split(['-', '_']).next())
            .is_some_and(|(a, b)| {
                (!left.contains(['-', '_']) || !right.contains(['-', '_']))
                    && a.eq_ignore_ascii_case(b)
            })
}

/// Builds `AnalyzeChunk` inputs respecting `.typsastra` `scriptLanguages` assignments
/// while preserving Typst prose scanning boundaries.
pub fn build_routed_analyze_chunks(
    text: &str,
    content_mode: AnalyzeContentMode,
    explicit_provider: Option<&str>,
    script_languages: &[ScriptLanguageAssignment],
    capabilities: &[ProviderCapabilities],
) -> Vec<AnalyzeChunk> {
    if explicit_provider.is_some() || script_languages.is_empty() {
        return vec![AnalyzeChunk {
            text: text.to_string(),
            start_utf16: 0,
            provider: explicit_provider.map(str::to_string),
            content_mode,
        }];
    }

    let prose_spans: Vec<(usize, usize)> = match content_mode {
        AnalyzeContentMode::PlainText => vec![(0, text.len())],
        AnalyzeContentMode::TypstSource => scan_typst_content(text)
            .into_iter()
            .filter_map(|(state, from, to, _)| {
                (state == ScanState::MarkupText && from < to).then_some((from, to))
            })
            .collect(),
    };

    let mut byte_to_utf16 = vec![0usize; text.len() + 1];
    let mut utf16_acc = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        for offset in byte_idx..byte_idx + ch.len_utf8() {
            byte_to_utf16[offset] = utf16_acc;
        }
        utf16_acc += ch.len_utf16();
    }
    byte_to_utf16[text.len()] = utf16_acc;

    let provider_for_script = |script: &str| -> Option<String> {
        let assigned = script_languages
            .iter()
            .find(|entry| entry.script.eq_ignore_ascii_case(script))?;
        capabilities
            .iter()
            .find(|cap| {
                cap.scripts.iter().any(|s| s.eq_ignore_ascii_case(script))
                    && same_language_tag(&cap.language_tag, &assigned.language_tag)
            })
            .map(|cap| cap.id.clone())
    };

    let mut chunks = Vec::new();
    for (span_start, span_end) in prose_spans {
        let span = &text[span_start..span_end];
        let mut run_start = 0usize;
        let mut current_script: Option<&'static str> = None;

        for (rel_idx, ch) in span.char_indices() {
            let ch_script = iso15924_script_for_char(ch);
            if ch_script == "Zyyy" {
                continue;
            }
            match current_script {
                None => current_script = Some(ch_script),
                Some(active) if active != ch_script => {
                    let abs_from = span_start + run_start;
                    let abs_to = span_start + rel_idx;
                    chunks.push(AnalyzeChunk {
                        text: text[abs_from..abs_to].to_string(),
                        start_utf16: byte_to_utf16[abs_from],
                        provider: provider_for_script(active),
                        content_mode: AnalyzeContentMode::PlainText,
                    });
                    run_start = rel_idx;
                    current_script = Some(ch_script);
                }
                _ => {}
            }
        }
        if run_start < span.len() {
            let abs_from = span_start + run_start;
            let abs_to = span_end;
            chunks.push(AnalyzeChunk {
                text: text[abs_from..abs_to].to_string(),
                start_utf16: byte_to_utf16[abs_from],
                provider: current_script.and_then(provider_for_script),
                content_mode: AnalyzeContentMode::PlainText,
            });
        }
    }
    chunks
}
