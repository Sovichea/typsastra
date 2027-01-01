use crate::diagnostics::{
    check_text_language, content_mode_for_path, LanguageIssue, SourcePositionIndex,
};
use crate::lexicon::{build_routed_analyze_chunks, ProjectLanguageContext};
use crate::provider::{AnalyzeContentMode, AnalyzeRequest};
use crate::registry::SegmentationRegistry;
use crate::scanner::{scan_typst_content, ScanState};
use icu_segmenter::GraphemeClusterSegmenter;
use ignore::WalkBuilder;
use khmer_segmenter::khmer_normalize_mapped;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub const MAX_EDITABLE_DOCUMENT_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEndingStyle {
    Lf,
    Crlf,
}

pub struct LoadedTextDocument {
    pub canonical_path: PathBuf,
    pub text: String,
    pub has_bom: bool,
    pub line_ending: LineEndingStyle,
    pub revision: String,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub fn validate_path_within_workspace(
    path: &Path,
    allowed_workspace_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let canonical = if path.exists() {
        dunce::canonicalize(path)
            .map_err(|e| format!("Failed to resolve path '{}': {e}", path.display()))?
    } else {
        let parent = path
            .parent()
            .ok_or_else(|| format!("Invalid path '{}'.", path.display()))?;
        let canonical_parent = dunce::canonicalize(parent).map_err(|e| {
            format!(
                "Parent directory '{}' does not exist: {e}",
                parent.display()
            )
        })?;
        let file_name = path
            .file_name()
            .ok_or_else(|| format!("Missing file name in '{}'.", path.display()))?;
        canonical_parent.join(file_name)
    };

    if let Some(root) = allowed_workspace_root {
        let canonical_root = dunce::canonicalize(root)
            .map_err(|e| format!("Failed to resolve workspace root '{}': {e}", root.display()))?;
        let inside = if cfg!(windows) {
            let norm_path = canonical.to_string_lossy().to_lowercase();
            let norm_root = canonical_root.to_string_lossy().to_lowercase();
            norm_path == norm_root
                || norm_path.starts_with(&format!("{}\\", norm_root.trim_end_matches(['\\', '/'])))
        } else {
            canonical.starts_with(&canonical_root)
        };
        if !inside {
            return Err(format!(
                "Path '{}' is outside the allowed workspace '{}'.",
                canonical.display(),
                canonical_root.display()
            ));
        }
    }

    Ok(canonical)
}

pub fn load_editable_document(
    path: &Path,
    allowed_workspace_root: Option<&Path>,
) -> Result<LoadedTextDocument, String> {
    let canonical_path = validate_path_within_workspace(path, allowed_workspace_root)?;
    if !canonical_path.is_file() {
        return Err(format!(
            "Target document does not exist or is not a file: {}",
            canonical_path.display()
        ));
    }
    let meta = canonical_path
        .metadata()
        .map_err(|e| format!("Failed to inspect {}: {e}", canonical_path.display()))?;
    if meta.len() > MAX_EDITABLE_DOCUMENT_BYTES {
        return Err(format!(
            "{} exceeds the 10 MB safety limit for MCP editing.",
            canonical_path.display()
        ));
    }
    let raw_bytes = std::fs::read(&canonical_path)
        .map_err(|e| format!("Failed to read {}: {e}", canonical_path.display()))?;
    if raw_bytes.contains(&0) {
        return Err(format!(
            "{} appears to be a binary file and cannot be edited as text.",
            canonical_path.display()
        ));
    }
    let revision = sha256_hex(&raw_bytes);
    let raw_str = std::str::from_utf8(&raw_bytes)
        .map_err(|_| format!("{} is not valid UTF-8 text.", canonical_path.display()))?;
    let has_bom = raw_str.starts_with('\u{FEFF}');
    let without_bom = raw_str.strip_prefix('\u{FEFF}').unwrap_or(raw_str);

    let crlf_count = without_bom.matches("\r\n").count();
    let lf_total = without_bom.matches('\n').count();
    let bare_lf_count = lf_total.saturating_sub(crlf_count);
    let line_ending = if crlf_count > bare_lf_count {
        LineEndingStyle::Crlf
    } else {
        LineEndingStyle::Lf
    };

    // Normalize in-memory representation to `\n` so line/column calculations are deterministic,
    // then restore original `LineEndingStyle` + BOM on disk write.
    let normalized_lf = if without_bom.contains('\r') {
        without_bom.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        without_bom.to_string()
    };

    Ok(LoadedTextDocument {
        canonical_path,
        text: normalized_lf,
        has_bom,
        line_ending,
        revision,
    })
}

pub fn encode_document_bytes(
    text_lf: &str,
    has_bom: bool,
    line_ending: LineEndingStyle,
) -> Vec<u8> {
    let normalized_newlines = text_lf.replace("\r\n", "\n").replace('\r', "\n");
    let body = match line_ending {
        LineEndingStyle::Lf => normalized_newlines,
        LineEndingStyle::Crlf => normalized_newlines.replace('\n', "\r\n"),
    };
    let mut bytes = Vec::with_capacity(body.len() + if has_bom { 3 } else { 0 });
    if has_bom {
        bytes.extend_from_slice("\u{FEFF}".as_bytes());
    }
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

pub fn write_document_atomically(
    canonical_path: &Path,
    text_lf: &str,
    has_bom: bool,
    line_ending: LineEndingStyle,
) -> Result<String, String> {
    let bytes = encode_document_bytes(text_lf, has_bom, line_ending);
    let new_revision = sha256_hex(&bytes);
    let parent = canonical_path.parent().ok_or_else(|| {
        format!(
            "Cannot resolve parent directory of {}",
            canonical_path.display()
        )
    })?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| {
        format!(
            "Failed to create temporary file in {}: {e}",
            parent.display()
        )
    })?;
    temp.write_all(&bytes)
        .map_err(|e| format!("Failed to write temporary file: {e}"))?;
    temp.flush()
        .map_err(|e| format!("Failed to flush temporary file: {e}"))?;
    temp.persist(canonical_path).map_err(|e| {
        format!(
            "Failed to atomically replace {}: {}",
            canonical_path.display(),
            e.error
        )
    })?;
    Ok(new_revision)
}

pub fn grapheme_boundary_set(text: &str) -> BTreeSet<usize> {
    let segmenter = GraphemeClusterSegmenter::new();
    segmenter.segment_str(text).collect()
}

pub fn validate_grapheme_boundaries(
    boundaries: &BTreeSet<usize>,
    text: &str,
    byte_from: usize,
    byte_to: usize,
) -> Result<(), String> {
    if byte_from > byte_to || byte_to > text.len() {
        return Err(format!(
            "Invalid byte range {byte_from}..{byte_to} for {}-byte document.",
            text.len()
        ));
    }
    if !boundaries.contains(&byte_from) {
        return Err(format!(
            "Edit start offset {byte_from} splits a Unicode extended grapheme cluster (e.g., mid-consonant/coeng/combining mark). Align edits to whole grapheme boundaries."
        ));
    }
    if !boundaries.contains(&byte_to) {
        return Err(format!(
            "Edit end offset {byte_to} splits a Unicode extended grapheme cluster (e.g., mid-consonant/coeng/combining mark). Align edits to whole grapheme boundaries."
        ));
    }
    Ok(())
}

pub fn build_compact_diff(before: &str, after: &str, max_lines: usize) -> String {
    if before == after {
        return "(no changes)".to_string();
    }
    let before_lines: Vec<&str> = before.split('\n').collect();
    let after_lines: Vec<&str> = after.split('\n').collect();

    let mut prefix = 0usize;
    while prefix < before_lines.len()
        && prefix < after_lines.len()
        && before_lines[prefix] == after_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < before_lines.len().saturating_sub(prefix)
        && suffix < after_lines.len().saturating_sub(prefix)
        && before_lines[before_lines.len() - 1 - suffix]
            == after_lines[after_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let before_end = before_lines.len() - suffix;
    let after_end = after_lines.len() - suffix;
    let ctx_start = prefix.saturating_sub(1);

    let mut out = Vec::new();
    out.push(format!(
        "@@ -{},{} +{},{} @@",
        prefix + 1,
        before_end.saturating_sub(prefix),
        prefix + 1,
        after_end.saturating_sub(prefix)
    ));
    if ctx_start < prefix {
        out.push(format!("  {}", before_lines[ctx_start]));
    }
    for &line in &before_lines[prefix..before_end] {
        if out.len() >= max_lines {
            out.push("... (diff truncated)".to_string());
            return out.join("\n");
        }
        out.push(format!("- {line}"));
    }
    for &line in &after_lines[prefix..after_end] {
        if out.len() >= max_lines {
            out.push("... (diff truncated)".to_string());
            return out.join("\n");
        }
        out.push(format!("+ {line}"));
    }
    if after_end < after_lines.len() && out.len() < max_lines {
        out.push(format!("  {}", after_lines[after_end]));
    }
    out.join("\n")
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentEditOperation {
    #[serde(default)]
    pub old_text: Option<String>,
    pub new_text: String,
    #[serde(default)]
    pub start_line: Option<usize>,
    #[serde(default)]
    pub start_col: Option<usize>,
    #[serde(default)]
    pub end_line: Option<usize>,
    #[serde(default)]
    pub end_col: Option<usize>,
    #[serde(default)]
    pub expected_occurrences: Option<usize>,
    #[serde(default)]
    pub replace_all: bool,
}

#[derive(Clone, Debug)]
pub struct EditDocumentRequest {
    pub path: PathBuf,
    pub allowed_workspace_root: Option<PathBuf>,
    pub edits: Vec<DocumentEditOperation>,
    pub expected_revision: Option<String>,
    pub normalize_nfc: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditDocumentResult {
    pub path: String,
    pub dry_run: bool,
    pub changed: bool,
    pub applied_replacements: usize,
    pub previous_revision: String,
    pub new_revision: String,
    pub diff_preview: String,
    pub post_edit_issues: Vec<LanguageIssue>,
}

pub fn edit_document(
    registry: &SegmentationRegistry,
    context: &ProjectLanguageContext,
    request: &EditDocumentRequest,
) -> Result<EditDocumentResult, String> {
    if request.edits.is_empty() {
        return Err("`edits` must contain at least one edit operation.".to_string());
    }
    let doc = load_editable_document(&request.path, request.allowed_workspace_root.as_deref())?;
    if let Some(ref expected) = request.expected_revision {
        if !expected.trim().is_empty() && expected.trim() != doc.revision {
            return Err(format!(
                "Revision mismatch for {}: expected {}, found {}. Re-read the document before editing.",
                doc.canonical_path.display(),
                expected.trim(),
                doc.revision
            ));
        }
    }

    let index = SourcePositionIndex::new(&doc.text);
    let boundaries = grapheme_boundary_set(&doc.text);
    let mut resolved_spans = Vec::<(usize, usize, String)>::new();

    for (edit_idx, op) in request.edits.iter().enumerate() {
        let normalized_insert = {
            let lf = op.new_text.replace("\r\n", "\n").replace('\r', "\n");
            if request.normalize_nfc {
                lf.nfc().collect::<String>()
            } else {
                lf
            }
        };

        let has_explicit_cols = op.start_col.is_some() || op.end_col.is_some();
        if has_explicit_cols {
            let start_line = op.start_line.ok_or_else(|| {
                format!(
                    "Edit #{}: `start_line` is required when `start_col`/`end_col` is set.",
                    edit_idx + 1
                )
            })?;
            let start_col = op.start_col.unwrap_or(1);
            let end_line = op.end_line.unwrap_or(start_line);
            let end_col = op.end_col.ok_or_else(|| {
                format!(
                    "Edit #{}: `end_col` is required when using line/column range editing.",
                    edit_idx + 1
                )
            })?;
            let byte_from = index.line_col_to_byte(start_line, start_col)?;
            let byte_to = index.line_col_to_byte(end_line, end_col)?;
            if byte_from > byte_to {
                return Err(format!(
                    "Edit #{}: start position ({start_line}:{start_col}) comes after end position ({end_line}:{end_col}).",
                    edit_idx + 1
                ));
            }
            validate_grapheme_boundaries(&boundaries, &doc.text, byte_from, byte_to)?;
            if let Some(ref expected_old) = op.old_text {
                let expected_lf = expected_old.replace("\r\n", "\n").replace('\r', "\n");
                let actual = &doc.text[byte_from..byte_to];
                if actual != expected_lf {
                    return Err(format!(
                        "Edit #{}: text at {start_line}:{start_col}..{end_line}:{end_col} did not match `old_text` (found {:?}).",
                        edit_idx + 1,
                        actual
                    ));
                }
            }
            resolved_spans.push((byte_from, byte_to, normalized_insert));
        } else if let Some(ref old_raw) = op.old_text {
            let needle = old_raw.replace("\r\n", "\n").replace('\r', "\n");
            if needle.is_empty() {
                return Err(format!(
                    "Edit #{}: `old_text` cannot be empty unless explicit `start_line`/`start_col`/`end_line`/`end_col` coordinates are provided.",
                    edit_idx + 1
                ));
            }
            let (search_from, search_to) = match (op.start_line, op.end_line) {
                (Some(sl), Some(el)) => index.line_range_bytes(sl, el)?,
                (Some(sl), None) => index.line_range_bytes(sl, sl)?,
                (None, Some(el)) => index.line_range_bytes(1, el)?,
                (None, None) => (0, doc.text.len()),
            };
            let slice = &doc.text[search_from..search_to];
            let matches: Vec<(usize, usize)> = slice
                .match_indices(&needle)
                .map(|(rel, _)| (search_from + rel, search_from + rel + needle.len()))
                .collect();
            if matches.is_empty() {
                return Err(format!(
                    "Edit #{}: `old_text` ({:?}) was not found in the target range.",
                    edit_idx + 1,
                    needle
                ));
            }
            if !op.replace_all {
                let expected_count = op.expected_occurrences.unwrap_or(1);
                if matches.len() != expected_count {
                    return Err(format!(
                        "Edit #{}: expected {expected_count} occurrence(s) of `old_text`, found {}. Provide surrounding lines, `start_line`/`end_line`, `expected_occurrences`, or `replace_all: true`.",
                        edit_idx + 1,
                        matches.len()
                    ));
                }
            }
            for (from, to) in matches {
                validate_grapheme_boundaries(&boundaries, &doc.text, from, to)?;
                resolved_spans.push((from, to, normalized_insert.clone()));
            }
        } else {
            return Err(format!(
                "Edit #{}: provide either `old_text` or (`start_line`, `start_col`, `end_line`, `end_col`).",
                edit_idx + 1
            ));
        }
    }

    resolved_spans.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for pair in resolved_spans.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err(
                "Overlapping edits detected in a single `edit_document` call; combine adjacent edits into one range."
                    .to_string(),
            );
        }
    }

    let mut updated = String::with_capacity(doc.text.len());
    let mut cursor = 0usize;
    let mut touched_new_ranges = Vec::<(usize, usize)>::new();
    for (from, to, ref replacement) in &resolved_spans {
        updated.push_str(&doc.text[cursor..*from]);
        let new_start = updated.len();
        updated.push_str(replacement);
        let new_end = updated.len();
        touched_new_ranges.push((new_start, new_end));
        cursor = *to;
    }
    updated.push_str(&doc.text[cursor..]);

    let changed = updated != doc.text;
    let diff_preview = build_compact_diff(&doc.text, &updated, 80);
    let new_revision = if !changed {
        doc.revision.clone()
    } else if request.dry_run {
        sha256_hex(&encode_document_bytes(
            &updated,
            doc.has_bom,
            doc.line_ending,
        ))
    } else {
        write_document_atomically(&doc.canonical_path, &updated, doc.has_bom, doc.line_ending)?
    };

    // Run post-edit language diagnostics scoped to edited lines so the AI immediately catches typos
    let post_index = SourcePositionIndex::new(&updated);
    let mut touched_lines = BTreeSet::new();
    for (ns, ne) in touched_new_ranges {
        let (sl, _) = post_index.byte_to_line_col(ns);
        let (el, _) = post_index.byte_to_line_col(ne);
        for l in sl..=el {
            touched_lines.insert(l);
        }
    }

    let path_str = doc.canonical_path.to_string_lossy().replace('\\', "/");
    let full_check = check_text_language(
        registry,
        &updated,
        Some(&path_str),
        content_mode_for_path(&doc.canonical_path),
        context,
        &[],
        5,
    )?;
    let post_edit_issues: Vec<LanguageIssue> = full_check
        .issues
        .into_iter()
        .filter(|issue| touched_lines.contains(&issue.line))
        .collect();

    Ok(EditDocumentResult {
        path: path_str,
        dry_run: request.dry_run,
        changed,
        applied_replacements: resolved_spans.len(),
        previous_revision: doc.revision,
        new_revision,
        diff_preview,
        post_edit_issues,
    })
}

#[derive(Clone, Debug)]
pub struct ReplaceInProseRequest {
    pub path: PathBuf,
    pub allowed_workspace_root: Option<PathBuf>,
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub whole_token: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReplacementSummary {
    pub path: String,
    pub replacements: usize,
    pub previous_revision: String,
    pub new_revision: String,
    pub diff_preview: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceInProseResult {
    pub dry_run: bool,
    pub files_modified: usize,
    pub total_replacements: usize,
    pub files: Vec<FileReplacementSummary>,
}

fn is_prose_safe_context(text: &str, from: usize, to: usize) -> bool {
    let prev = text[..from].chars().next_back();
    if matches!(prev, Some('#' | '@' | '\\' | '_')) {
        return false;
    }
    let next = text[to..].chars().next();
    if matches!(next, Some('@')) {
        return false;
    }
    let line_start = text[..from].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let before = &text[line_start..from];
    if before
        .rsplit_once(char::is_whitespace)
        .map(|(_, tok)| tok)
        .unwrap_or(before)
        .contains("://")
    {
        return false;
    }
    true
}

fn find_prose_replacement_ranges(
    registry: &SegmentationRegistry,
    context: &ProjectLanguageContext,
    text: &str,
    mode: AnalyzeContentMode,
    query: &str,
    case_sensitive: bool,
    whole_token: bool,
) -> Result<Vec<(usize, usize)>, String> {
    if whole_token {
        let capabilities = registry.provider_capabilities()?;
        let chunks =
            build_routed_analyze_chunks(text, mode, None, &context.script_languages, &capabilities);
        let analysis = registry.analyze_ranges(AnalyzeRequest {
            chunks,
            user_dictionary: context.user_dictionary.clone(),
        })?;
        let index = SourcePositionIndex::new(text);
        let query_fold = query.to_lowercase();
        let mut ranges = Vec::new();
        for tok in analysis.tokens {
            let matched = if case_sensitive {
                tok.source_text == query || tok.normalized_text == query
            } else {
                tok.source_text.to_lowercase() == query_fold
                    || tok.normalized_text.to_lowercase() == query_fold
            };
            if matched {
                if let Some(byte_range) =
                    index.utf16_range_to_bytes(tok.source_from_utf16, tok.source_to_utf16)
                {
                    ranges.push(byte_range);
                }
            }
        }
        return Ok(ranges);
    }

    let boundaries = grapheme_boundary_set(text);
    let spans: Vec<(usize, usize)> = match mode {
        AnalyzeContentMode::PlainText => vec![(0, text.len())],
        AnalyzeContentMode::TypstSource => scan_typst_content(text)
            .into_iter()
            .filter_map(|(state, from, to, _)| {
                (state == ScanState::MarkupText && from < to).then_some((from, to))
            })
            .collect(),
    };

    let mut ranges = Vec::new();
    if case_sensitive {
        for (span_from, span_to) in spans {
            let span = &text[span_from..span_to];
            for (rel, _) in span.match_indices(query) {
                let abs_from = span_from + rel;
                let abs_to = abs_from + query.len();
                if boundaries.contains(&abs_from)
                    && boundaries.contains(&abs_to)
                    && (mode == AnalyzeContentMode::PlainText
                        || is_prose_safe_context(text, abs_from, abs_to))
                {
                    ranges.push((abs_from, abs_to));
                }
            }
        }
    } else {
        let query_chars: Vec<String> = query
            .chars()
            .map(|c| c.to_lowercase().to_string())
            .collect();
        if query_chars.is_empty() {
            return Ok(ranges);
        }
        for (span_from, span_to) in spans {
            let span_chars: Vec<(usize, char, String)> = text[span_from..span_to]
                .char_indices()
                .map(|(b, ch)| (span_from + b, ch, ch.to_lowercase().to_string()))
                .collect();
            let mut idx = 0usize;
            while idx + query_chars.len() <= span_chars.len() {
                let matches = span_chars[idx..idx + query_chars.len()]
                    .iter()
                    .zip(query_chars.iter())
                    .all(|((_, _, lc), q)| lc == q);
                if matches {
                    let abs_from = span_chars[idx].0;
                    let last = &span_chars[idx + query_chars.len() - 1];
                    let abs_to = last.0 + last.1.len_utf8();
                    if boundaries.contains(&abs_from)
                        && boundaries.contains(&abs_to)
                        && (mode == AnalyzeContentMode::PlainText
                            || is_prose_safe_context(text, abs_from, abs_to))
                    {
                        ranges.push((abs_from, abs_to));
                        idx += query_chars.len();
                        continue;
                    }
                }
                idx += 1;
            }
        }
    }
    Ok(ranges)
}

pub fn replace_in_prose(
    registry: &SegmentationRegistry,
    context: &ProjectLanguageContext,
    request: &ReplaceInProseRequest,
) -> Result<ReplaceInProseResult, String> {
    if request.query.is_empty() {
        return Err("`query` cannot be empty.".to_string());
    }
    let canonical_target =
        validate_path_within_workspace(&request.path, request.allowed_workspace_root.as_deref())?;

    let mut target_files = Vec::<PathBuf>::new();
    if canonical_target.is_file() {
        target_files.push(canonical_target);
    } else if canonical_target.is_dir() {
        let walker = WalkBuilder::new(&canonical_target)
            .hidden(true)
            .git_ignore(true)
            .build();
        for entry in walker.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    matches!(e.to_ascii_lowercase().as_str(), "typ" | "md" | "txt")
                })
            {
                target_files.push(p.to_path_buf());
            }
        }
        target_files.sort();
    } else {
        return Err(format!(
            "Target path does not exist: {}",
            canonical_target.display()
        ));
    }

    let replacement_lf = request
        .replacement
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut modified_summaries = Vec::new();
    let mut total_replacements = 0usize;

    for file_path in target_files {
        let Ok(doc) = load_editable_document(&file_path, request.allowed_workspace_root.as_deref())
        else {
            continue;
        };
        let mode = content_mode_for_path(&doc.canonical_path);
        let ranges = find_prose_replacement_ranges(
            registry,
            context,
            &doc.text,
            mode,
            &request.query,
            request.case_sensitive,
            request.whole_token,
        )?;
        if ranges.is_empty() {
            continue;
        }

        let mut updated = String::with_capacity(doc.text.len());
        let mut cursor = 0usize;
        for &(from, to) in &ranges {
            if from < cursor {
                continue;
            }
            updated.push_str(&doc.text[cursor..from]);
            updated.push_str(&replacement_lf);
            cursor = to;
        }
        updated.push_str(&doc.text[cursor..]);
        if updated == doc.text {
            continue;
        }

        let diff_preview = build_compact_diff(&doc.text, &updated, 60);
        let new_revision = if request.dry_run {
            sha256_hex(&encode_document_bytes(
                &updated,
                doc.has_bom,
                doc.line_ending,
            ))
        } else {
            write_document_atomically(&doc.canonical_path, &updated, doc.has_bom, doc.line_ending)?
        };

        total_replacements += ranges.len();
        modified_summaries.push(FileReplacementSummary {
            path: doc.canonical_path.to_string_lossy().replace('\\', "/"),
            replacements: ranges.len(),
            previous_revision: doc.revision,
            new_revision,
            diff_preview,
        });
    }

    Ok(ReplaceInProseResult {
        dry_run: request.dry_run,
        files_modified: modified_summaries.len(),
        total_replacements,
        files: modified_summaries,
    })
}

#[derive(Clone, Debug)]
pub struct NormalizeDocumentRequest {
    pub path: PathBuf,
    pub allowed_workspace_root: Option<PathBuf>,
    pub apply_nfc: bool,
    pub normalize_khmer_clusters: bool,
    pub strip_body_bom: bool,
    pub collapse_duplicate_zwsp: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizeDocumentResult {
    pub path: String,
    pub dry_run: bool,
    pub changed: bool,
    pub normalized_prose_spans: usize,
    pub previous_revision: String,
    pub new_revision: String,
    pub diff_preview: String,
}

fn normalize_khmer_runs_in_span(span: &str) -> String {
    let mut out = String::with_capacity(span.len());
    let mut khmer_start = None::<usize>;
    for (idx, ch) in span.char_indices() {
        let is_khmer = ('\u{1780}'..='\u{17FF}').contains(&ch);
        match (khmer_start, is_khmer) {
            (None, true) => khmer_start = Some(idx),
            (None, false) => out.push(ch),
            (Some(start), false) => {
                out.push_str(&khmer_normalize_mapped(&span[start..idx]).text);
                out.push(ch);
                khmer_start = None;
            }
            (Some(_), true) => {}
        }
    }
    if let Some(start) = khmer_start {
        out.push_str(&khmer_normalize_mapped(&span[start..]).text);
    }
    out
}

pub fn normalize_document_unicode(
    request: &NormalizeDocumentRequest,
) -> Result<NormalizeDocumentResult, String> {
    let doc = load_editable_document(&request.path, request.allowed_workspace_root.as_deref())?;
    let mode = content_mode_for_path(&doc.canonical_path);
    let spans: Vec<(ScanState, usize, usize)> = match mode {
        AnalyzeContentMode::PlainText => vec![(ScanState::MarkupText, 0, doc.text.len())],
        AnalyzeContentMode::TypstSource => scan_typst_content(&doc.text)
            .into_iter()
            .map(|(state, from, to, _)| (state, from, to))
            .collect(),
    };

    let mut updated = String::with_capacity(doc.text.len());
    let mut normalized_prose_spans = 0usize;

    for (state, from, to) in spans {
        let original = &doc.text[from..to];
        if state != ScanState::MarkupText || original.is_empty() {
            updated.push_str(original);
            continue;
        }
        let mut transformed = original.to_string();
        if request.strip_body_bom && transformed.contains('\u{FEFF}') {
            transformed = transformed.replace('\u{FEFF}', "");
        }
        if request.collapse_duplicate_zwsp && transformed.contains("\u{200B}\u{200B}") {
            while transformed.contains("\u{200B}\u{200B}") {
                transformed = transformed.replace("\u{200B}\u{200B}", "\u{200B}");
            }
        }
        if request.apply_nfc {
            transformed = transformed.nfc().collect();
        }
        if request.normalize_khmer_clusters {
            transformed = normalize_khmer_runs_in_span(&transformed);
        }
        if transformed != original {
            normalized_prose_spans += 1;
        }
        updated.push_str(&transformed);
    }

    let changed = updated != doc.text;
    let diff_preview = build_compact_diff(&doc.text, &updated, 80);
    let new_revision = if !changed {
        doc.revision.clone()
    } else if request.dry_run {
        sha256_hex(&encode_document_bytes(
            &updated,
            doc.has_bom,
            doc.line_ending,
        ))
    } else {
        write_document_atomically(&doc.canonical_path, &updated, doc.has_bom, doc.line_ending)?
    };

    Ok(NormalizeDocumentResult {
        path: doc.canonical_path.to_string_lossy().replace('\\', "/"),
        dry_run: request.dry_run,
        changed,
        normalized_prose_spans,
        previous_revision: doc.revision,
        new_revision,
        diff_preview,
    })
}
