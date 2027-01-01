pub mod diagnostics;
pub mod editing;
pub mod fonts;
pub mod lexicon;
pub mod paths;
pub mod provider;
pub mod registry;
pub mod scanner;

pub use provider::{
    validate_license, AnalyzeChunk, AnalyzeContentMode, AnalyzeRequest, AnalyzeResponse,
    CompletionRequest, CompletionResponse, EditorToken, LanguageSegmenter, ProviderCapabilities,
    ProviderFailure, SegmentToken, SuggestionRequest, SuggestionResponse, TextAnalysis,
    PROVIDER_CAPABILITY_SCHEMA_VERSION,
};
pub use registry::{
    default_pattern_for_language_tag, install_custom_hunspell_dictionary_to_dir,
    install_hunspell_dictionary_to_dir, list_hunspell_catalog_in_dir,
    remove_hunspell_dictionary_from_dir, CustomHunspellInstallRequest, CustomHunspellMetadata,
    HunspellCatalogEntry, SegmentationRegistry,
};
pub use scanner::{scan_typst_content, ScanState};
