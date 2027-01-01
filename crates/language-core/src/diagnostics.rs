use crate::lexicon::{
    build_routed_analyze_chunks, iso15924_script_for_char, LanguageTerminologyEntry,
    ProjectLanguageContext, TerminologyEntry,
};
use crate::provider::{
    AnalyzeContentMode, AnalyzeRequest, ProviderCapabilities, ProviderFailure, SuggestionRequest,
};
use crate::registry::{list_hunspell_catalog_in_dir, SegmentationRegistry};
use ignore::WalkBuilder;
use khmer_segmenter::kdict::coeng_da_ta_variants;
use khmer_segmenter::khmer_normalize_mapped;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use unicode_normalization::{is_nfc, UnicodeNormalization};

pub struct SourcePositionIndex<'a> {
    text: &'a str,
    utf16_to_byte: Vec<Option<usize>>,
    line_starts_byte: Vec<usize>,
}

impl<'a> SourcePositionIndex<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut utf16_to_byte = vec![None; text.encode_utf16().count() + 1];
        let mut utf16_offset = 0usize;
        let mut line_starts_byte = vec![0usize];
        for (byte_offset, ch) in text.char_indices() {
            utf16_to_byte[utf16_offset] = Some(byte_offset);
            utf16_offset += ch.len_utf16();
            if ch == '\n' {
                line_starts_byte.push(byte_offset + 1);
            }
        }
        utf16_to_byte[utf16_offset] = Some(text.len());
        Self {
            text,
            utf16_to_byte,
            line_starts_byte,
        }
    }

    pub fn utf16_range_to_bytes(
        &self,
        from_utf16: usize,
        to_utf16: usize,
    ) -> Option<(usize, usize)> {
        let start = self.utf16_to_byte.get(from_utf16).copied().flatten()?;
        let end = self.utf16_to_byte.get(to_utf16).copied().flatten()?;
        (start <= end && end <= self.text.len()).then_some((start, end))
    }

    /// Converts a UTF-8 byte offset into 1-based `(line, char_column)`.
    pub fn byte_to_line_col(&self, byte_offset: usize) -> (usize, usize) {
        let clamped = byte_offset.min(self.text.len());
        let line_idx = self
            .line_starts_byte
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        let line_start = self.line_starts_byte[line_idx];
        let col_chars = self.text[line_start..clamped].chars().count() + 1;
        (line_idx + 1, col_chars)
    }

    /// Converts 1-based `(line, char_column)` into a UTF-8 byte offset.
    pub fn line_col_to_byte(&self, line: usize, col: usize) -> Result<usize, String> {
        if line == 0 || line > self.line_starts_byte.len() {
            return Err(format!(
                "Line {line} is out of range (document has {} line(s)).",
                self.line_starts_byte.len()
            ));
        }
        if col == 0 {
            return Err("Column numbers are 1-based and must be >= 1.".to_string());
        }
        let line_start = self.line_starts_byte[line - 1];
        let line_end = self
            .line_starts_byte
            .get(line)
            .copied()
            .unwrap_or(self.text.len());
        let mut raw_line = &self.text[line_start..line_end];
        if let Some(stripped) = raw_line.strip_suffix('\n') {
            raw_line = stripped;
        }
        if let Some(stripped) = raw_line.strip_suffix('\r') {
            raw_line = stripped;
        }
        let target_chars = col - 1;
        if target_chars == 0 {
            return Ok(line_start);
        }
        let mut seen = 0usize;
        for (rel_byte, ch) in raw_line.char_indices() {
            seen += 1;
            if seen == target_chars {
                return Ok(line_start + rel_byte + ch.len_utf8());
            }
        }
        Err(format!(
            "Column {col} is out of range on line {line} (line has {} character(s)).",
            raw_line.chars().count()
        ))
    }

    pub fn line_range_bytes(
        &self,
        start_line: usize,
        end_line: usize,
    ) -> Result<(usize, usize), String> {
        if start_line == 0 || end_line < start_line || end_line > self.line_starts_byte.len() {
            return Err(format!(
                "Invalid line range {start_line}..={end_line} (document has {} line(s)).",
                self.line_starts_byte.len()
            ));
        }
        let from = self.line_starts_byte[start_line - 1];
        let to = self
            .line_starts_byte
            .get(end_line)
            .copied()
            .unwrap_or(self.text.len());
        Ok((from, to))
    }

    pub fn line_snippet(&self, line_1based: usize) -> String {
        if line_1based == 0 || line_1based > self.line_starts_byte.len() {
            return String::new();
        }
        let start = self.line_starts_byte[line_1based - 1];
        let end = self
            .line_starts_byte
            .get(line_1based)
            .copied()
            .unwrap_or(self.text.len());
        self.text[start..end]
            .trim_end_matches(['\r', '\n'])
            .chars()
            .take(200)
            .collect()
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentedTokenDetail {
    pub provider: String,
    pub source_text: String,
    pub normalized_text: String,
    pub known: bool,
    pub known_prefix: bool,
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub byte_from: usize,
    pub byte_to: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentTextReport {
    pub content_mode: String,
    pub token_count: usize,
    pub unknown_count: usize,
    pub segmented_preview: String,
    pub tokens: Vec<SegmentedTokenDetail>,
    pub failures: Vec<ProviderFailure>,
}

pub fn content_mode_for_path(path: &Path) -> AnalyzeContentMode {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("typ") => AnalyzeContentMode::TypstSource,
        _ => AnalyzeContentMode::PlainText,
    }
}

pub fn segment_text_detailed(
    registry: &SegmentationRegistry,
    text: &str,
    content_mode: AnalyzeContentMode,
    explicit_provider: Option<&str>,
    context: &ProjectLanguageContext,
) -> Result<SegmentTextReport, String> {
    let capabilities = registry.provider_capabilities()?;
    let chunks = build_routed_analyze_chunks(
        text,
        content_mode,
        explicit_provider,
        &context.script_languages,
        &capabilities,
    );
    let response = registry.analyze_ranges(AnalyzeRequest {
        chunks,
        user_dictionary: context.user_dictionary.clone(),
    })?;

    let index = SourcePositionIndex::new(text);
    let mut tokens = Vec::with_capacity(response.tokens.len());
    for tok in response.tokens {
        let Some((byte_from, byte_to)) =
            index.utf16_range_to_bytes(tok.source_from_utf16, tok.source_to_utf16)
        else {
            continue;
        };
        let (line, start_col) = index.byte_to_line_col(byte_from);
        let (_, end_col) = index.byte_to_line_col(byte_to);
        tokens.push(SegmentedTokenDetail {
            provider: tok.provider,
            source_text: tok.source_text,
            normalized_text: tok.normalized_text,
            known: tok.known,
            known_prefix: tok.known_prefix,
            line,
            start_col,
            end_col,
            byte_from,
            byte_to,
        });
    }

    let segmented_preview = build_segmented_preview(text, &tokens);
    let unknown_count = tokens.iter().filter(|t| !t.known).count();
    Ok(SegmentTextReport {
        content_mode: match content_mode {
            AnalyzeContentMode::TypstSource => "typstSource".to_string(),
            AnalyzeContentMode::PlainText => "plainText".to_string(),
        },
        token_count: tokens.len(),
        unknown_count,
        segmented_preview,
        tokens,
        failures: response.failures,
    })
}

fn build_segmented_preview(text: &str, tokens: &[SegmentedTokenDetail]) -> String {
    if tokens.is_empty() {
        return text.chars().take(500).collect();
    }
    let mut out = String::with_capacity(text.len() + tokens.len());
    let mut cursor = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.byte_from > cursor {
            out.push_str(&text[cursor..tok.byte_from]);
        } else if idx > 0 && tok.byte_from == cursor {
            out.push('|');
        }
        out.push_str(&tok.source_text);
        if !tok.known {
            out.push('?');
        }
        cursor = tok.byte_to;
    }
    if cursor < text.len() {
        out.push_str(&text[cursor..]);
    }
    if out.chars().count() > 2000 {
        let mut truncated: String = out.chars().take(2000).collect();
        truncated.push_str("...");
        truncated
    } else {
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LanguageIssueKind {
    UnknownWord,
    TerminologyCaseMismatch,
    NormalizationWarning,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageIssue {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub kind: LanguageIssueKind,
    pub provider: String,
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub byte_from: usize,
    pub byte_to: usize,
    pub source_text: String,
    pub normalized_text: String,
    pub line_snippet: String,
    pub suggestions: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageCheckSummary {
    pub files_checked: usize,
    pub total_tokens: usize,
    pub total_issues: usize,
    pub issues_by_provider: BTreeMap<String, usize>,
    pub uninstalled_script_hints: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageCheckReport {
    pub summary: LanguageCheckSummary,
    pub issues: Vec<LanguageIssue>,
    pub failures: Vec<ProviderFailure>,
}

fn provider_language_family(provider_id: &str, capabilities: &[ProviderCapabilities]) -> String {
    capabilities
        .iter()
        .find(|cap| cap.id == provider_id)
        .map(|cap| {
            cap.language_tag
                .split(['-', '_'])
                .next()
                .unwrap_or(&cap.language_tag)
                .to_ascii_lowercase()
        })
        .unwrap_or_else(|| "und".to_string())
}

enum TerminologyMatch {
    Accepted,
    CaseMismatch(String),
    None,
}

fn check_terminology_match(
    word: &str,
    language_family: &str,
    global: &[TerminologyEntry],
    scoped: &[LanguageTerminologyEntry],
    user_dictionary: &[String],
) -> TerminologyMatch {
    if user_dictionary.iter().any(|entry| entry == word) {
        // Also check if an exact-case terminology rule exists for this word
        let has_case_rule = global
            .iter()
            .any(|t| t.exact_case && t.term.eq_ignore_ascii_case(word) && t.term != word)
            || scoped.iter().any(|t| {
                t.language_family.eq_ignore_ascii_case(language_family)
                    && t.exact_case
                    && t.term.eq_ignore_ascii_case(word)
                    && t.term != word
            });
        if !has_case_rule {
            return TerminologyMatch::Accepted;
        }
    }

    let all_rules = global
        .iter()
        .map(|t| (t.term.as_str(), t.exact_case))
        .chain(
            scoped
                .iter()
                .filter(|t| t.language_family.eq_ignore_ascii_case(language_family))
                .map(|t| (t.term.as_str(), t.exact_case)),
        );

    let mut case_mismatch_target = None::<String>;
    for (term, exact_case) in all_rules {
        if term == word {
            return TerminologyMatch::Accepted;
        }
        if term.to_lowercase() == word.to_lowercase() {
            if !exact_case {
                return TerminologyMatch::Accepted;
            } else {
                case_mismatch_target = Some(term.to_string());
            }
        }
    }
    match case_mismatch_target {
        Some(preferred) => TerminologyMatch::CaseMismatch(preferred),
        None => TerminologyMatch::None,
    }
}

fn detect_uninstalled_script_hints(
    registry: &SegmentationRegistry,
    text: &str,
    capabilities: &[ProviderCapabilities],
) -> Vec<String> {
    let mut scripts_present = BTreeSet::new();
    for ch in text.chars() {
        let script = iso15924_script_for_char(ch);
        if script != "Zyyy" {
            scripts_present.insert(script);
        }
    }
    let data_dir = registry.data_dir().ok().flatten();
    let catalog = list_hunspell_catalog_in_dir(data_dir.as_deref());
    let mut hints = Vec::new();
    for script in scripts_present {
        let already_covered = capabilities
            .iter()
            .any(|cap| cap.scripts.iter().any(|s| s.eq_ignore_ascii_case(script)));
        if !already_covered {
            let available_locales: Vec<String> = catalog
                .iter()
                .filter(|entry| {
                    !entry.installed && entry.scripts.iter().any(|s| s.eq_ignore_ascii_case(script))
                })
                .map(|entry| format!("{} ({})", entry.locale, entry.display_name))
                .collect();
            if !available_locales.is_empty() {
                hints.push(format!(
                    "Script '{script}' detected in text, but no dictionary is installed yet. Available via `manage_dictionaries` / `typsastra-mcp dict install`: {}",
                    available_locales.join(", ")
                ));
            }
        }
    }
    hints
}

pub fn check_text_language(
    registry: &SegmentationRegistry,
    text: &str,
    file_label: Option<&str>,
    content_mode: AnalyzeContentMode,
    context: &ProjectLanguageContext,
    extra_dictionary: &[String],
    max_suggestions_per_issue: usize,
) -> Result<LanguageCheckReport, String> {
    let capabilities = registry.provider_capabilities()?;
    let mut merged_user_dict = context.user_dictionary.clone();
    for word in extra_dictionary {
        let trimmed = word.trim();
        if !trimmed.is_empty() && !merged_user_dict.iter().any(|w| w == trimmed) {
            merged_user_dict.push(trimmed.to_string());
        }
    }

    let chunks = build_routed_analyze_chunks(
        text,
        content_mode,
        None,
        &context.script_languages,
        &capabilities,
    );
    let response = registry.analyze_ranges(AnalyzeRequest {
        chunks,
        user_dictionary: merged_user_dict.clone(),
    })?;

    let index = SourcePositionIndex::new(text);
    let total_tokens = response.tokens.len();
    let mut issues = Vec::new();
    let mut issues_by_provider: BTreeMap<String, usize> = BTreeMap::new();
    let suggestion_limit = max_suggestions_per_issue.min(20);

    for tok in response.tokens {
        let Some((byte_from, byte_to)) =
            index.utf16_range_to_bytes(tok.source_from_utf16, tok.source_to_utf16)
        else {
            continue;
        };
        let lang_family = provider_language_family(&tok.provider, &capabilities);
        let term_check = check_terminology_match(
            &tok.source_text,
            &lang_family,
            &context.global_terminology,
            &context.language_terminology,
            &merged_user_dict,
        );

        let clean_source: String = tok
            .source_text
            .chars()
            .filter(|&c| !matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}'))
            .collect();
        let khmer_norm_changed =
            tok.provider == "khmer-segmenter" && tok.normalized_text != clean_source;

        let (kind, suggestions) = match term_check {
            TerminologyMatch::Accepted if !khmer_norm_changed => continue,
            TerminologyMatch::CaseMismatch(preferred) => {
                (LanguageIssueKind::TerminologyCaseMismatch, vec![preferred])
            }
            _ if !tok.known => {
                let suggs = if suggestion_limit > 0 {
                    registry
                        .suggestions_for(&SuggestionRequest {
                            provider: tok.provider.clone(),
                            word: tok.normalized_text.clone(),
                            limit: suggestion_limit,
                        })
                        .map(|res| res.suggestions)
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                (LanguageIssueKind::UnknownWord, suggs)
            }
            _ if khmer_norm_changed => (
                LanguageIssueKind::NormalizationWarning,
                vec![tok.normalized_text.clone()],
            ),
            _ => continue,
        };

        let (line, start_col) = index.byte_to_line_col(byte_from);
        let (_, end_col) = index.byte_to_line_col(byte_to);
        *issues_by_provider.entry(tok.provider.clone()).or_insert(0) += 1;
        issues.push(LanguageIssue {
            file: file_label.map(str::to_string),
            kind,
            provider: tok.provider,
            line,
            start_col,
            end_col,
            byte_from,
            byte_to,
            source_text: tok.source_text,
            normalized_text: tok.normalized_text,
            line_snippet: index.line_snippet(line),
            suggestions,
        });
    }

    let uninstalled_script_hints = detect_uninstalled_script_hints(registry, text, &capabilities);
    Ok(LanguageCheckReport {
        summary: LanguageCheckSummary {
            files_checked: 1,
            total_tokens,
            total_issues: issues.len(),
            issues_by_provider,
            uninstalled_script_hints,
        },
        issues,
        failures: response.failures,
    })
}

pub fn check_path_language(
    registry: &SegmentationRegistry,
    target_path: &Path,
    explicit_content_mode: Option<AnalyzeContentMode>,
    context: &ProjectLanguageContext,
    extra_dictionary: &[String],
    max_suggestions_per_issue: usize,
) -> Result<LanguageCheckReport, String> {
    if !target_path.exists() {
        return Err(format!("Path does not exist: {}", target_path.display()));
    }
    if target_path.is_file() {
        let bytes = std::fs::read(target_path)
            .map_err(|e| format!("Failed to read {}: {e}", target_path.display()))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| format!("{} is not valid UTF-8 text.", target_path.display()))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mode = explicit_content_mode.unwrap_or_else(|| content_mode_for_path(target_path));
        let label = target_path.to_string_lossy().replace('\\', "/");
        return check_text_language(
            registry,
            text,
            Some(&label),
            mode,
            context,
            extra_dictionary,
            max_suggestions_per_issue,
        );
    }

    let mut files_checked = 0usize;
    let mut total_tokens = 0usize;
    let mut all_issues = Vec::new();
    let mut all_failures = Vec::new();
    let mut issues_by_provider: BTreeMap<String, usize> = BTreeMap::new();
    let mut hints_seen = BTreeSet::new();
    let mut uninstalled_script_hints = Vec::new();

    let walker = WalkBuilder::new(target_path)
        .hidden(true)
        .git_ignore(true)
        .build();

    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if !matches!(ext.as_deref(), Some("typ" | "md" | "txt")) {
            continue;
        }
        let Ok(meta) = path.metadata() else {
            continue;
        };
        if meta.len() > 10 * 1024 * 1024 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let rel = path
            .strip_prefix(target_path)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let mode = explicit_content_mode.unwrap_or_else(|| content_mode_for_path(path));
        let report = check_text_language(
            registry,
            text,
            Some(&rel),
            mode,
            context,
            extra_dictionary,
            max_suggestions_per_issue,
        )?;
        files_checked += 1;
        total_tokens += report.summary.total_tokens;
        for (prov, count) in report.summary.issues_by_provider {
            *issues_by_provider.entry(prov).or_insert(0) += count;
        }
        for hint in report.summary.uninstalled_script_hints {
            if hints_seen.insert(hint.clone()) {
                uninstalled_script_hints.push(hint);
            }
        }
        all_issues.extend(report.issues);
        all_failures.extend(report.failures);
    }

    Ok(LanguageCheckReport {
        summary: LanguageCheckSummary {
            files_checked,
            total_tokens,
            total_issues: all_issues.len(),
            issues_by_provider,
            uninstalled_script_hints,
        },
        issues: all_issues,
        failures: all_failures,
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvisibleCharacterOccurrence {
    pub codepoint: String,
    pub name: &'static str,
    pub line: usize,
    pub col: usize,
    pub byte_offset: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KhmerRunDiagnostic {
    pub line: usize,
    pub col: usize,
    pub source_text: String,
    pub canonical_normalized: String,
    pub order_changed: bool,
    pub has_trailing_or_invalid_coeng: bool,
    pub has_duplicate_dependent_vowel: bool,
    pub coeng_da_ta_variants: Vec<String>,
    pub codepoints: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptRunSummary {
    pub script: &'static str,
    pub char_count: usize,
    pub start_line: usize,
    pub start_col: usize,
    pub sample: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnicodeInspectionReport {
    pub char_count: usize,
    pub byte_len: usize,
    pub is_nfc: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nfc_normalized: Option<String>,
    pub invisible_characters: Vec<InvisibleCharacterOccurrence>,
    pub khmer_diagnostics: Vec<KhmerRunDiagnostic>,
    pub script_runs: Vec<ScriptRunSummary>,
}

fn invisible_char_name(ch: char) -> Option<&'static str> {
    match ch {
        '\u{200B}' => Some("ZERO WIDTH SPACE (ZWSP)"),
        '\u{200C}' => Some("ZERO WIDTH NON-JOINER (ZWNJ)"),
        '\u{200D}' => Some("ZERO WIDTH JOINER (ZWJ)"),
        '\u{2060}' => Some("WORD JOINER (WJ)"),
        '\u{FEFF}' => Some("ZERO WIDTH NO-BREAK SPACE / BOM"),
        '\u{00AD}' => Some("SOFT HYPHEN"),
        '\u{200E}' => Some("LEFT-TO-RIGHT MARK (LRM)"),
        '\u{200F}' => Some("RIGHT-TO-LEFT MARK (RLM)"),
        '\u{202A}' => Some("LEFT-TO-RIGHT EMBEDDING"),
        '\u{202B}' => Some("RIGHT-TO-LEFT EMBEDDING"),
        '\u{202C}' => Some("POP DIRECTIONAL FORMATTING"),
        '\u{202D}' => Some("LEFT-TO-RIGHT OVERRIDE"),
        '\u{202E}' => Some("RIGHT-TO-LEFT OVERRIDE"),
        '\u{2066}' => Some("LEFT-TO-RIGHT ISOLATE"),
        '\u{2067}' => Some("RIGHT-TO-LEFT ISOLATE"),
        '\u{2068}' => Some("FIRST STRONG ISOLATE"),
        '\u{2069}' => Some("POP DIRECTIONAL ISOLATE"),
        _ => None,
    }
}

fn analyze_khmer_run(run: &str, line: usize, col: usize) -> KhmerRunDiagnostic {
    let mapped = khmer_normalize_mapped(run);
    let order_changed = mapped.text != run;
    let chars: Vec<char> = run.chars().collect();

    let mut has_trailing_or_invalid_coeng = false;
    let mut has_duplicate_dependent_vowel = false;
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '\u{17D2}' {
            let valid_target = chars
                .get(idx + 1)
                .is_some_and(|&next| ('\u{1780}'..='\u{17B3}').contains(&next));
            if !valid_target {
                has_trailing_or_invalid_coeng = true;
            }
        }
        if ('\u{17B6}'..='\u{17C5}').contains(&ch) && chars.get(idx + 1) == Some(&ch) {
            has_duplicate_dependent_vowel = true;
        }
    }

    let variants: Vec<String> = if run.chars().count() <= 64 {
        coeng_da_ta_variants(run)
    } else {
        Vec::new()
    };
    let codepoints: Vec<String> = chars
        .iter()
        .take(64)
        .map(|&ch| format!("U+{:04X}", ch as u32))
        .collect();

    KhmerRunDiagnostic {
        line,
        col,
        source_text: run.to_string(),
        canonical_normalized: mapped.text,
        order_changed,
        has_trailing_or_invalid_coeng,
        has_duplicate_dependent_vowel,
        coeng_da_ta_variants: variants,
        codepoints,
    }
}

pub fn inspect_unicode_text(text: &str) -> UnicodeInspectionReport {
    let index = SourcePositionIndex::new(text);
    let nfc_ok = is_nfc(text);
    let nfc_normalized = (!nfc_ok).then(|| text.nfc().collect::<String>());

    let mut invisible_characters = Vec::new();
    let mut script_runs = Vec::<ScriptRunSummary>::new();
    let mut active_script: Option<(&'static str, usize, usize, String)> = None;

    let mut khmer_diagnostics = Vec::new();
    let mut khmer_start: Option<usize> = None;

    for (byte_offset, ch) in text.char_indices() {
        if let Some(name) = invisible_char_name(ch) {
            let (line, col) = index.byte_to_line_col(byte_offset);
            invisible_characters.push(InvisibleCharacterOccurrence {
                codepoint: format!("U+{:04X}", ch as u32),
                name,
                line,
                col,
                byte_offset,
            });
        }

        let is_khmer = ('\u{1780}'..='\u{17FF}').contains(&ch);
        match (khmer_start, is_khmer) {
            (None, true) => khmer_start = Some(byte_offset),
            (Some(start), false) => {
                let (line, col) = index.byte_to_line_col(start);
                khmer_diagnostics.push(analyze_khmer_run(&text[start..byte_offset], line, col));
                khmer_start = None;
            }
            _ => {}
        }

        let script = iso15924_script_for_char(ch);
        if script != "Zyyy" {
            match &mut active_script {
                Some((curr, _, count, sample)) if *curr == script => {
                    *count += 1;
                    if sample.chars().count() < 24 {
                        sample.push(ch);
                    }
                }
                Some((curr, start_byte, count, sample)) => {
                    let (start_line, start_col) = index.byte_to_line_col(*start_byte);
                    script_runs.push(ScriptRunSummary {
                        script: *curr,
                        char_count: *count,
                        start_line,
                        start_col,
                        sample: std::mem::take(sample),
                    });
                    active_script = Some((script, byte_offset, 1, ch.to_string()));
                }
                None => {
                    active_script = Some((script, byte_offset, 1, ch.to_string()));
                }
            }
        }
    }

    if let Some(start) = khmer_start {
        let (line, col) = index.byte_to_line_col(start);
        khmer_diagnostics.push(analyze_khmer_run(&text[start..], line, col));
    }
    if let Some((script, start_byte, count, sample)) = active_script {
        let (start_line, start_col) = index.byte_to_line_col(start_byte);
        script_runs.push(ScriptRunSummary {
            script,
            char_count: count,
            start_line,
            start_col,
            sample,
        });
    }

    UnicodeInspectionReport {
        char_count: text.chars().count(),
        byte_len: text.len(),
        is_nfc: nfc_ok,
        nfc_normalized,
        invisible_characters,
        khmer_diagnostics,
        script_runs,
    }
}
