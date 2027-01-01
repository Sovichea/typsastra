use tauri::Manager;
pub use typsastra_language_core::{
    install_hunspell_dictionary_to_dir, list_hunspell_catalog_in_dir,
    remove_hunspell_dictionary_from_dir, AnalyzeRequest, AnalyzeResponse, CompletionRequest,
    CompletionResponse, HunspellCatalogEntry, ProviderCapabilities, SegmentationRegistry,
    SuggestionRequest, SuggestionResponse,
};

#[tauri::command]
pub fn get_provider_capabilities(
    registry: tauri::State<'_, SegmentationRegistry>,
) -> Result<Vec<ProviderCapabilities>, String> {
    registry.provider_capabilities()
}

#[tauri::command]
pub fn list_hunspell_catalog(
    app_handle: tauri::AppHandle,
) -> Result<Vec<HunspellCatalogEntry>, String> {
    let data_dir = app_handle
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("Failed to locate app data directory: {error}"))?;
    Ok(list_hunspell_catalog_in_dir(Some(&data_dir)))
}

#[tauri::command]
pub async fn install_hunspell_dictionary(
    app_handle: tauri::AppHandle,
    registry: tauri::State<'_, SegmentationRegistry>,
    locale: String,
) -> Result<Vec<ProviderCapabilities>, String> {
    let data_dir = app_handle
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("Failed to locate app data directory: {error}"))?;
    install_hunspell_dictionary_to_dir(registry.inner(), &data_dir, &locale).await
}

#[tauri::command]
pub async fn remove_hunspell_dictionary(
    app_handle: tauri::AppHandle,
    registry: tauri::State<'_, SegmentationRegistry>,
    locale: String,
) -> Result<Vec<ProviderCapabilities>, String> {
    let data_dir = app_handle
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("Failed to locate app data directory: {error}"))?;
    remove_hunspell_dictionary_from_dir(registry.inner(), &data_dir, &locale)
}

#[tauri::command]
pub async fn analyze_language_ranges(
    registry: tauri::State<'_, SegmentationRegistry>,
    request: AnalyzeRequest,
) -> Result<AnalyzeResponse, String> {
    let registry = registry.inner().clone();
    tokio::task::spawn_blocking(move || registry.analyze_ranges(request))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn language_suggestions(
    registry: tauri::State<'_, SegmentationRegistry>,
    request: SuggestionRequest,
) -> Result<SuggestionResponse, String> {
    let registry = registry.inner().clone();
    tokio::task::spawn_blocking(move || registry.suggestions_for(&request))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn complete_language_word(
    registry: tauri::State<'_, SegmentationRegistry>,
    request: CompletionRequest,
) -> Result<Option<CompletionResponse>, String> {
    let registry = registry.inner().clone();
    tokio::task::spawn_blocking(move || registry.complete_word(&request))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use typsastra_language_core::{AnalyzeChunk, AnalyzeContentMode};

    #[test]
    fn shared_segmentation_registry_analyzes_khmer_and_english_typst_prose() {
        let registry = SegmentationRegistry::new().expect("segmentation registry");
        let capabilities = registry.provider_capabilities().expect("capabilities");
        assert!(capabilities.iter().any(|c| c.id == "khmer-segmenter"));
        assert!(capabilities.iter().any(|c| c.id == "hunspell:en_US"));

        let response = registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![AnalyzeChunk {
                    text: "= ភាសាខ្មែរ\nHello #rect(width: 10pt)[ពិភពលោក] $x_1 + y_2$".to_string(),
                    start_utf16: 0,
                    provider: None,
                    content_mode: AnalyzeContentMode::TypstSource,
                }],
                user_dictionary: Vec::new(),
            })
            .expect("analyze Typst source");
        assert!(response.failures.is_empty());
        assert!(response.tokens.iter().any(|t| t.source_text == "ភាសា"));
        assert!(response.tokens.iter().any(|t| t.source_text == "ខ្មែរ"));
        assert!(response.tokens.iter().any(|t| t.source_text == "Hello"));
        assert!(!response.tokens.iter().any(|t| t.source_text == "rect"));
    }

    #[test]
    fn khmer_reference_provider_fixtures_are_locked() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct KhmerFixture {
            fixture_version: u32,
            upstream_commit: String,
            segmentation: Vec<KhmerSegCase>,
            completion: Vec<KhmerCompCase>,
        }
        #[derive(serde::Deserialize)]
        struct KhmerSegCase {
            name: String,
            input: String,
            tokens: Vec<serde_json::Value>,
        }
        #[derive(serde::Deserialize)]
        struct KhmerCompCase {
            name: String,
            input: String,
            cursor: usize,
            from: usize,
            to: usize,
            first: String,
        }

        let fixture: KhmerFixture =
            serde_json::from_str(include_str!("../../tests/fixtures/khmer/provider.json"))
                .expect("Khmer provider reference fixture");
        assert_eq!(fixture.fixture_version, 1);
        assert_eq!(
            fixture.upstream_commit,
            "d21973f2860663c9e1f183094e56cb79c39da8fd"
        );

        let registry = SegmentationRegistry::new().expect("registry");
        for case in fixture.segmentation {
            let res = registry
                .analyze_ranges(AnalyzeRequest {
                    chunks: vec![AnalyzeChunk {
                        text: case.input.clone(),
                        start_utf16: 0,
                        provider: Some("khmer-segmenter".to_string()),
                        content_mode: AnalyzeContentMode::PlainText,
                    }],
                    user_dictionary: Vec::new(),
                })
                .unwrap_or_else(|e| panic!("{}: {e}", case.name));
            let khmer_count = res
                .tokens
                .iter()
                .filter(|t| {
                    t.normalized_text
                        .chars()
                        .any(|c| ('\u{1780}'..='\u{17d3}').contains(&c))
                })
                .count();
            assert_eq!(khmer_count, case.tokens.len(), "{}", case.name);
        }
        for case in fixture.completion {
            let comp = registry
                .complete_word(&CompletionRequest {
                    provider: "khmer-segmenter".to_string(),
                    text: case.input,
                    cursor_utf16: case.cursor,
                    limit: 10,
                    user_dictionary: Vec::new(),
                })
                .unwrap_or_else(|e| panic!("{}: {e}", case.name))
                .unwrap_or_else(|| panic!("{}: missing completion", case.name));
            assert_eq!(comp.from, case.from, "{}", case.name);
            assert_eq!(comp.to, case.to, "{}", case.name);
            assert_eq!(
                comp.options.first().map(String::as_str),
                Some(case.first.as_str()),
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn lao_catalog_and_custom_provider_bridge_remain_intact() {
        let catalog = list_hunspell_catalog_in_dir(None);
        let lao = catalog
            .iter()
            .find(|entry| entry.locale == "lo_LA")
            .expect("Lao catalog entry");
        assert_eq!(lao.provider_type, "dictionary-plus-tokenizer");
        assert_eq!(lao.boundary_mode, "icu4x-dictionary");
        assert_eq!(lao.support_level, "enhanced");
    }
}

#[cfg(test)]
mod license_tests {
    use super::*;
    use typsastra_language_core::validate_license;

    #[test]
    fn all_registered_providers_have_licenses() {
        let providers = SegmentationRegistry::new()
            .expect("registry")
            .provider_capabilities()
            .expect("provider capabilities");
        for provider in &providers {
            validate_license(&provider.id, &provider.license).unwrap_or_else(|e| panic!("{e}"));
        }
    }
}
