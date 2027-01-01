use crate::provider::{
    validate_license, AnalyzeContentMode, AnalyzeRequest, AnalyzeResponse, CompletionRequest,
    CompletionResponse, EditorToken, LanguageSegmenter, ProviderCapabilities, ProviderFailure,
    SegmentToken, SuggestionRequest, SuggestionResponse, TextAnalysis,
    PROVIDER_CAPABILITY_SCHEMA_VERSION,
};
use crate::scanner::{scan_typst_content, ScanState};
use icu_segmenter::{options::WordBreakInvariantOptions, WordSegmenter, WordSegmenterBorrowed};
use khmer_segmenter::kdict::coeng_da_ta_variants;
use khmer_segmenter::{
    KhmerSegmenter, SegmenterConfig, SpellcheckProfile, SpellingAccuracy, SpellingAuthority,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::RwLock;

const KHMER_DICTIONARY: &[u8] =
    include_bytes!("../../../src-tauri/resources/language-providers/khmer/khmer_dictionary.kdict");
const EN_US_AFF: &str =
    include_str!("../../../src-tauri/resources/dictionaries/hunspell/en_US/en_US.aff");
const EN_US_DIC: &str =
    include_str!("../../../src-tauri/resources/dictionaries/hunspell/en_US/en_US.dic");
const LIBREOFFICE_RAW_BASE: &str =
    "https://raw.githubusercontent.com/LibreOffice/dictionaries/master";
const CUSTOM_PROVIDER_METADATA_FILE: &str = "custom_provider.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomHunspellMetadata {
    pub locale: String,
    pub display_name: String,
    pub language_tag: String,
    pub pattern: String,
    pub version: String,
    pub license: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomHunspellInstallRequest {
    pub locale: String,
    pub aff_path: PathBuf,
    pub dic_path: PathBuf,
    pub display_name: Option<String>,
    pub language_tag: Option<String>,
    pub pattern: Option<String>,
    pub version: Option<String>,
    pub license: Option<String>,
}

#[derive(Clone, Copy)]
struct HunspellCatalogSpec {
    locale: &'static str,
    display_name: &'static str,
    language_tag: &'static str,
    pattern: &'static str,
    aff_path: &'static str,
    dic_path: &'static str,
    aff_size: u64,
    aff_hash: &'static str,
    dic_size: u64,
    dic_hash: &'static str,
    license: &'static str,
    version: &'static str,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HunspellCatalogEntry {
    pub schema_version: u32,
    pub id: String,
    pub locale: String,
    pub display_name: String,
    pub language_tag: String,
    pub scripts: Vec<String>,
    pub installed: bool,
    pub bundled: bool,
    pub source: String,
    pub support_level: String,
    pub stability: String,
    pub boundary_mode: String,
    pub boundary_quality: String,
    pub correction_quality: String,
    pub supports_spellcheck: bool,
    pub supports_corrections: bool,
    pub supports_completion: bool,
    pub supports_segmentation: bool,
    pub supports_custom_dictionary: bool,
    pub has_editing_policy: bool,
    pub provider_type: String,
    pub download_size: u64,
    pub license: String,
    pub version: String,
    pub checksum: String,
}

const HUNSPELL_CATALOG: &[HunspellCatalogSpec] = &[
    HunspellCatalogSpec {
        locale: "ar",
        display_name: "Arabic",
        language_tag: "ar",
        pattern: "[\\u0600-\\u06FF\\u0750-\\u077F\\u08A0-\\u08FF][\\u0600-\\u06FF\\u0750-\\u077F\\u08A0-\\u08FF\\u064B-\\u065F'’\\-]*",
        aff_path: "ar/ar.aff",
        dic_path: "ar/ar.dic",
        aff_size: 86949,
        aff_hash: "cec30b8621001e49618feb05aec1984c5fcfbf7d2ec309901d5cbf66585217a3",
        dic_size: 7217161,
        dic_hash: "2a3e5367f61c1583734db9d66734f5603e6be5c2d227cf5c5cd7e4ca586e34fe",
        license: "GPL-3.0 or MPL-1.1 or LGPL-3.0",
        version: "2020.10.01",
    },
    HunspellCatalogSpec {
        locale: "bn_BD",
        display_name: "Bengali (Bangladesh)",
        language_tag: "bn-BD",
        pattern: "[\\u0980-\\u09FF][\\u0980-\\u09FF'’\\-]*",
        aff_path: "bn_BD/bn_BD.aff",
        dic_path: "bn_BD/bn_BD.dic",
        aff_size: 125422,
        aff_hash: "6beeacefab0f691cb415c9ab8de227091a3be65510c3d8c0479513b261e61b97",
        dic_size: 2237684,
        dic_hash: "cfc78b361861a726d22f0654d7c4e0b47f843c4a9e8b605c4c99e91ea683e116",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2019.06.01",
    },
    HunspellCatalogSpec {
        locale: "bo",
        display_name: "Tibetan",
        language_tag: "bo",
        pattern: "[\\u0F00-\\u0FFF][\\u0F00-\\u0FFF'’\\-]*",
        aff_path: "bo/bo.aff",
        dic_path: "bo/bo.dic",
        aff_size: 1706,
        aff_hash: "b1b4501d05bd269c1edb01d62e9d04536697ee22afadd2b2bc0d068a7bfaa5b4",
        dic_size: 4637,
        dic_hash: "92e2ed6d89627852befd08572a5d8241674614083ffa53b66418fd68b49c85b5",
        license: "GPL-3.0",
        version: "2018.12.01",
    },
    HunspellCatalogSpec {
        locale: "gu_IN",
        display_name: "Gujarati",
        language_tag: "gu-IN",
        pattern: "[\\u0A80-\\u0AFF][\\u0A80-\\u0AFF'’\\-]*",
        aff_path: "gu_IN/gu_IN.aff",
        dic_path: "gu_IN/gu_IN.dic",
        aff_size: 174,
        aff_hash: "79e7588cd644906e55b5cff8b78a47f285d94091f8d7d0e2855678caee4fdb26",
        dic_size: 3792870,
        dic_hash: "6039093a92e927a1ff08b756bd5cb5a8ad50700254f6d07bb81d7f2ac50ac364",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2020.08.01",
    },
    HunspellCatalogSpec {
        locale: "he_IL",
        display_name: "Hebrew",
        language_tag: "he-IL",
        pattern: "[\\u0590-\\u05FF][\\u0590-\\u05FF'’\\-]*",
        aff_path: "he_IL/he_IL.aff",
        dic_path: "he_IL/he_IL.dic",
        aff_size: 78883,
        aff_hash: "6caf86b3a545be5614f135d33a48baa244a59aca43f051dda6173d5d9cbc7700",
        dic_size: 7796259,
        dic_hash: "5f5331f90ed775bd527f6fb7ad1ead9a1b7d8ce46ad640c2387d9d1dc91d3058",
        license: "GPL-2.0 or LGPL-2.1",
        version: "2021.05.01",
    },
    HunspellCatalogSpec {
        locale: "hi_IN",
        display_name: "Hindi",
        language_tag: "hi-IN",
        pattern: "[\\u0900-\\u097F][\\u0900-\\u097F'’\\-]*",
        aff_path: "hi_IN/hi_IN.aff",
        dic_path: "hi_IN/hi_IN.dic",
        aff_size: 12671,
        aff_hash: "3ab96772dc3d1cdbec4141798efb8b7a091b92c9acbeb5dfd3c4998a5c508302",
        dic_size: 5004835,
        dic_hash: "1e01f962a02638ef73e3f8de3c44bfd854f7059d31c9fa96cff0b73a2840f9d9",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2020.08.01",
    },
    HunspellCatalogSpec {
        locale: "lo_LA",
        display_name: "Lao",
        language_tag: "lo-LA",
        pattern: "[\\u0E80-\\u0EFF][\\u0E80-\\u0EFF'’\\-]*",
        aff_path: "lo_LA/lo_LA.aff",
        dic_path: "lo_LA/lo_LA.dic",
        aff_size: 10,
        aff_hash: "7f6d7c55043d4b09d0a4380720847457b7954048bf1dac70512593006bae8c37",
        dic_size: 671495,
        dic_hash: "766af9e9e114e70702bb9c1491b9057f7ae9f9eaa9745288d4a93aa702e7e018",
        license: "GPL-3.0",
        version: "2019.10.01",
    },
    HunspellCatalogSpec {
        locale: "mr_IN",
        display_name: "Marathi",
        language_tag: "mr-IN",
        pattern: "[\\u0900-\\u097F][\\u0900-\\u097F'’\\-]*",
        aff_path: "mr_IN/mr_IN.aff",
        dic_path: "mr_IN/mr_IN.dic",
        aff_size: 30158,
        aff_hash: "f870dde7dc0e50b15467b159c3c4c893c339936f1aa3642a4ab3303a13510ed9",
        dic_size: 1036511,
        dic_hash: "fe1112d88208b928dc2cca76f18bc3161b99c67b483778ed67fe5877461eb25a",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2020.08.01",
    },
    HunspellCatalogSpec {
        locale: "ne_NP",
        display_name: "Nepali",
        language_tag: "ne-NP",
        pattern: "[\\u0900-\\u097F][\\u0900-\\u097F'’\\-]*",
        aff_path: "ne_NP/ne_NP.aff",
        dic_path: "ne_NP/ne_NP.dic",
        aff_size: 14162,
        aff_hash: "ab53d76a82da5229d484ce0d4c892f6c1ffba5fddeb7bac73685cbf590ae130d",
        dic_size: 874372,
        dic_hash: "f3e8877d0f7f12c3ab7ef812388a77c20a9fcd3f8cc24d973709ec517150598d",
        license: "GPL-3.0",
        version: "2020.04.01",
    },
    HunspellCatalogSpec {
        locale: "pa_IN",
        display_name: "Punjabi",
        language_tag: "pa-IN",
        pattern: "[\\u0A00-\\u0A7F][\\u0A00-\\u0A7F'’\\-]*",
        aff_path: "pa_IN/pa_IN.aff",
        dic_path: "pa_IN/pa_IN.dic",
        aff_size: 2513,
        aff_hash: "fff90e3f46c11a50f887df1beb815eab9687bea2c67ceef9bb21d5151bea11b7",
        dic_size: 37108,
        dic_hash: "d164c74799990d6142e5976f88d6a57016f5e2609eef0fa36d2711093ffffc25",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2020.08.01",
    },
    HunspellCatalogSpec {
        locale: "si_LK",
        display_name: "Sinhala",
        language_tag: "si-LK",
        pattern: "[\\u0D80-\\u0DFF][\\u0D80-\\u0DFF'’\\-]*",
        aff_path: "si_LK/si_LK.aff",
        dic_path: "si_LK/si_LK.dic",
        aff_size: 197175,
        aff_hash: "d188ccc49f06ce50ccb80ab9f3d08808dfb5caeb039c09cde55c8664ca6d8643",
        dic_size: 851377,
        dic_hash: "d6ce8cef2bbf184459bb3073d2ddc246afa914efaf8fc438b32e8d7724abfcfd",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2020.10.01",
    },
    HunspellCatalogSpec {
        locale: "ta_IN",
        display_name: "Tamil",
        language_tag: "ta-IN",
        pattern: "[\\u0B80-\\u0BFF][\\u0B80-\\u0BFF'’\\-]*",
        aff_path: "ta_IN/ta_IN.aff",
        dic_path: "ta_IN/ta_IN.dic",
        aff_size: 12114,
        aff_hash: "e05c53e643a141efc1e9c00c5f6532a6fd8ac547b998e1347aa8aea5817f2e15",
        dic_size: 2422307,
        dic_hash: "4c079bde24d3232d4195e78bd33bbe5fcb887ceb6363065574cec048d04bc756",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2020.08.01",
    },
    HunspellCatalogSpec {
        locale: "te_IN",
        display_name: "Telugu",
        language_tag: "te-IN",
        pattern: "[\\u0C00-\\u0C7F][\\u0C00-\\u0C7F'’\\-]*",
        aff_path: "te_IN/te_IN.aff",
        dic_path: "te_IN/te_IN.dic",
        aff_size: 160,
        aff_hash: "24883e46a03ebb381f40ce2c0ae59c30c6e3e14808de224c0005935bf3565b1e",
        dic_size: 3402272,
        dic_hash: "d8f2eb5301199b1e8874545c9ffc5058fc1d2cc76ea1fdf0765338501906b719",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2020.08.01",
    },
    HunspellCatalogSpec {
        locale: "th_TH",
        display_name: "Thai",
        language_tag: "th-TH",
        pattern: "[\\u0E00-\\u0E7F][\\u0E00-\\u0E7F'’\\-]*",
        aff_path: "th_TH/th_TH.aff",
        dic_path: "th_TH/th_TH.dic",
        aff_size: 1555,
        aff_hash: "a99ba46a0899a9155cd0d4f7f823ef9f5686281220ae2eb355c8b576d166e243",
        dic_size: 1239954,
        dic_hash: "42e9f145eb6744a3a24c498e143229a7ce7fb2cb67c8e8e94b42fde808dbf28f",
        license: "GPL-2.0 or LGPL-2.1",
        version: "2021.01.01",
    },
    HunspellCatalogSpec {
        locale: "vi_VN",
        display_name: "Vietnamese",
        language_tag: "vi-VN",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "vi/vi_VN.aff",
        dic_path: "vi/vi_VN.dic",
        aff_size: 788,
        aff_hash: "b58b31ba3cfbf1c5a3730f2cceb8652604180770020f291d2cf6c6fecc9721f4",
        dic_size: 39852,
        dic_hash: "21d59c8385d2ac8d708bc5dfe83b62753d7769a8b2c9c38d319ce5c57bfba0c7",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "2021.03.01",
    },
    HunspellCatalogSpec {
        locale: "en_GB",
        display_name: "English (UK)",
        language_tag: "en-GB",
        pattern: "[A-Za-z][A-Za-z'’\\-]*",
        aff_path: "en/en_GB.aff",
        dic_path: "en/en_GB.dic",
        aff_size: 44158,
        aff_hash: "0fd6ed120ef28957847d98ba5149b117e27116cf81b5aa36208453f6755a36fd",
        dic_size: 1230571,
        dic_hash: "04e90f34f5263bf26780e9c4a442e9ad16584e227af49ddd1b3b21b01df5b29c",
        license: "LGPL-2.1 or GPL-2.0 or MPL-1.1",
        version: "2022.06.01",
    },
    HunspellCatalogSpec {
        locale: "en_AU",
        display_name: "English (Australia)",
        language_tag: "en-AU",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "en/en_AU.aff",
        dic_path: "en/en_AU.dic",
        aff_size: 3205,
        aff_hash: "e746c882dd6f303c2c46e7452804b9201115a6942cfeb15f18f8edf774d2e24e",
        dic_size: 554336,
        dic_hash: "aa07c46571f306b79fc1bc534357ed357af15687381b26f891ba66e8a2caed89",
        license: "LGPL-2.1 or BSD-3-Clause",
        version: "2025.04.01",
    },
    HunspellCatalogSpec {
        locale: "en_CA",
        display_name: "English (Canada)",
        language_tag: "en-CA",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "en/en_CA.aff",
        dic_path: "en/en_CA.dic",
        aff_size: 3205,
        aff_hash: "e746c882dd6f303c2c46e7452804b9201115a6942cfeb15f18f8edf774d2e24e",
        dic_size: 551583,
        dic_hash: "53096689870246a78fa408b1e7a8c49bc140bd466a84a384cfb509445fff7173",
        license: "LGPL-2.1 or BSD-3-Clause",
        version: "2025.04.01",
    },
    HunspellCatalogSpec {
        locale: "en_ZA",
        display_name: "English (South Africa)",
        language_tag: "en-ZA",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "en/en_ZA.aff",
        dic_path: "en/en_ZA.dic",
        aff_size: 43842,
        aff_hash: "5ddaf2bd123df16cbb887adf7dd835593200d0454703c461714886833c9ddec9",
        dic_size: 998279,
        dic_hash: "a438af6c6bfa9b25208d72c6ebf53507e178d6e6d285895e97870c36193433b1",
        license: "LGPL-2.1 or GPL-2.0 or MPL-1.1",
        version: "2025.04.01",
    },
    HunspellCatalogSpec {
        locale: "es_ES",
        display_name: "Spanish (Spain)",
        language_tag: "es-ES",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_ES.aff",
        dic_path: "es/es_ES.dic",
        aff_size: 169202,
        aff_hash: "e73a9bf8e1383f4986a5dc9e2fbed49371c0c61f511c626d15586bd433c1cad9",
        dic_size: 715989,
        dic_hash: "6975dddec3d5d2c676069537bc67b4b5f786c65c5d4cf6703a82acf779ac9ec1",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2022.08.01",
    },
    HunspellCatalogSpec {
        locale: "es_AR",
        display_name: "Spanish (Argentina)",
        language_tag: "es-AR",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_AR.aff",
        dic_path: "es/es_AR.dic",
        aff_size: 171527,
        aff_hash: "e9a96514295f8664db270d024c345700ccb9410a384eb71aec0fe5f0931d8c70",
        dic_size: 707817,
        dic_hash: "4fe3e193425bb3841ee218d36a9fc95d85b8daa8909363bdbba55a2f9f4e3d1d",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_BO",
        display_name: "Spanish (Bolivia)",
        language_tag: "es-BO",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_BO.aff",
        dic_path: "es/es_BO.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 702886,
        dic_hash: "c882b993a0ae83c94ab94c4b84a8f8300979e0e44fc4dceb2f15eaba521a30e7",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_CL",
        display_name: "Spanish (Chile)",
        language_tag: "es-CL",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_CL.aff",
        dic_path: "es/es_CL.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 705568,
        dic_hash: "e249a50ed9c9b939801bd2ba12099c9decb59217782c59fc65e7f72831b0b401",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_CO",
        display_name: "Spanish (Colombia)",
        language_tag: "es-CO",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_CO.aff",
        dic_path: "es/es_CO.dic",
        aff_size: 160081,
        aff_hash: "243d5dc50b68261dd10118799724beb95a6c19d4f9d6848ebfc977430bf2f8e2",
        dic_size: 751422,
        dic_hash: "10f5e38e1c6898194cd860c237b1569725f721eb5eb0705e3a7158c69652c226",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_CR",
        display_name: "Spanish (Costa Rica)",
        language_tag: "es-CR",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_CR.aff",
        dic_path: "es/es_CR.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 700936,
        dic_hash: "073b27663394a297eb1c896419b5b5518bd5b345acfe244d00968433ad9709bd",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_CU",
        display_name: "Spanish (Cuba)",
        language_tag: "es-CU",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_CU.aff",
        dic_path: "es/es_CU.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 702808,
        dic_hash: "3fc1bb0eeffdb99ec8851166453b8d32745da51e9d1036c689f2512dd22c887c",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_DO",
        display_name: "Spanish (Dominican Republic)",
        language_tag: "es-DO",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_DO.aff",
        dic_path: "es/es_DO.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 699651,
        dic_hash: "194293e1785b2a0ce9b8166cdc4164afebc1ef57db92305786b32350fcb13832",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_EC",
        display_name: "Spanish (Ecuador)",
        language_tag: "es-EC",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_EC.aff",
        dic_path: "es/es_EC.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 701539,
        dic_hash: "caeea1b6bb09c80ca1ff36c81a02ca868fe709f330ac4303806cbf1cd7a6bc0b",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_GQ",
        display_name: "Spanish (Equatorial Guinea)",
        language_tag: "es-GQ",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_GQ.aff",
        dic_path: "es/es_GQ.dic",
        aff_size: 171524,
        aff_hash: "674c5a4b4d39fd3b4452f045a4e6e0649db4a2ce23f5903df8c311e21f1a757c",
        dic_size: 835304,
        dic_hash: "967175eb16b2cccd8f1ed327098c279848840fff6fe0f729fcf614ec77c54380",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_GT",
        display_name: "Spanish (Guatemala)",
        language_tag: "es-GT",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_GT.aff",
        dic_path: "es/es_GT.dic",
        aff_size: 162395,
        aff_hash: "2cdfcb8d86b70090b3f23f2fe2b6d9d6cfa5f76c803fa8229c674af2b87e6adc",
        dic_size: 700565,
        dic_hash: "f424e3546db88d36b38bbc735fd01126296a4f7500ca1368d7017fac561107e7",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_HN",
        display_name: "Spanish (Honduras)",
        language_tag: "es-HN",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_HN.aff",
        dic_path: "es/es_HN.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 702581,
        dic_hash: "a1fa7c74a68cb4e7746bae221dd53a27467c320a1cdc2d712cf55926896ee28d",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_MX",
        display_name: "Spanish (Mexico)",
        language_tag: "es-MX",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_MX.aff",
        dic_path: "es/es_MX.dic",
        aff_size: 160081,
        aff_hash: "d966cb748e4a688ed75ec84b50c0835ac438e5325ee4fce703a093794f9cba7e",
        dic_size: 723507,
        dic_hash: "44ce35af220962c68f97962776639bef271f7d90a85ba924b539a36e33315f82",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_NI",
        display_name: "Spanish (Nicaragua)",
        language_tag: "es-NI",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_NI.aff",
        dic_path: "es/es_NI.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 701487,
        dic_hash: "4d7ecc54d369aab904733e64729fffa42413412e14e6a27a32f7fbd56e9161b9",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_PA",
        display_name: "Spanish (Panama)",
        language_tag: "es-PA",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_PA.aff",
        dic_path: "es/es_PA.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 700221,
        dic_hash: "bd87e7e25b776d8fe96c4197360909b41d45289ec91c7c47eb000948c04a3ae2",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_PE",
        display_name: "Spanish (Peru)",
        language_tag: "es-PE",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_PE.aff",
        dic_path: "es/es_PE.dic",
        aff_size: 160081,
        aff_hash: "d966cb748e4a688ed75ec84b50c0835ac438e5325ee4fce703a093794f9cba7e",
        dic_size: 715404,
        dic_hash: "1d810a0a319fee329000538cf4df76621bb71228172558b87490f8b9c19b9d75",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_PH",
        display_name: "Spanish (Philippines)",
        language_tag: "es-PH",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_PH.aff",
        dic_path: "es/es_PH.dic",
        aff_size: 171524,
        aff_hash: "674c5a4b4d39fd3b4452f045a4e6e0649db4a2ce23f5903df8c311e21f1a757c",
        dic_size: 797554,
        dic_hash: "ce05ef779b88e398b9949cb873ee3cf0827685884116d48250d157f50faeb9b3",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_PR",
        display_name: "Spanish (Puerto Rico)",
        language_tag: "es-PR",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_PR.aff",
        dic_path: "es/es_PR.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 699760,
        dic_hash: "11e0815f41a25aac5d6871a13767b1c14a1c6ad5a7c40b359fc4c22f8297ff7f",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_PY",
        display_name: "Spanish (Paraguay)",
        language_tag: "es-PY",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_PY.aff",
        dic_path: "es/es_PY.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 700375,
        dic_hash: "f9a18929f9e5234bc4aba83df1744351156932cb47b77b2ed3358c3170bb41ff",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_SV",
        display_name: "Spanish (El Salvador)",
        language_tag: "es-SV",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_SV.aff",
        dic_path: "es/es_SV.dic",
        aff_size: 162395,
        aff_hash: "dc8213bb8fb08e51dd5869b348d873de23f89e3315656396ca3031fe1d7ffcea",
        dic_size: 700941,
        dic_hash: "3a015f4469046d37806bf374c4d88149cdf570f467a60732f50d736f23d9cac5",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_US",
        display_name: "Spanish (United States)",
        language_tag: "es-US",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_US.aff",
        dic_path: "es/es_US.dic",
        aff_size: 171524,
        aff_hash: "674c5a4b4d39fd3b4452f045a4e6e0649db4a2ce23f5903df8c311e21f1a757c",
        dic_size: 696235,
        dic_hash: "d46932a5c0ec3881fdf265333df4de45a73de51741baedcb5bb54d37b03979c8",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_UY",
        display_name: "Spanish (Uruguay)",
        language_tag: "es-UY",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_UY.aff",
        dic_path: "es/es_UY.dic",
        aff_size: 162371,
        aff_hash: "d7ace3a7ef1fdf6dc89701d37f109730c0bc19aeaeda0ecf59fc67a1c5c28232",
        dic_size: 702491,
        dic_hash: "9f05b75265a78bcd394993b7fee5f9f0e4031c41ce8915828c6fce8ee6579e13",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "es_VE",
        display_name: "Spanish (Venezuela)",
        language_tag: "es-VE",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "es/es_VE.aff",
        dic_path: "es/es_VE.dic",
        aff_size: 160081,
        aff_hash: "d966cb748e4a688ed75ec84b50c0835ac438e5325ee4fce703a093794f9cba7e",
        dic_size: 704472,
        dic_hash: "57eb3aa695c24e1f8f469ac86367b952194c08ee25bc2b761ba4681686ccc723",
        license: "GPL-3.0 or LGPL-3.0 or MPL-1.1",
        version: "2.9",
    },
    HunspellCatalogSpec {
        locale: "fr_FR",
        display_name: "French",
        language_tag: "fr-FR",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "fr_FR/dictionaries/fr.aff",
        dic_path: "fr_FR/dictionaries/fr.dic",
        aff_size: 199870,
        aff_hash: "c176610cd5dc4846806a65ddd029f422d87978bf58f224aa44222662a16a2de5",
        dic_size: 1236490,
        dic_hash: "b78a868e31dd6e373b6c3217969afb898a9acde828a5e7ef97308da42218c88c",
        license: "MPL-2.0",
        version: "2022.10.01",
    },
    HunspellCatalogSpec {
        locale: "de_DE",
        display_name: "German (Germany)",
        language_tag: "de-DE",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "de/de_DE_frami.aff",
        dic_path: "de/de_DE_frami.dic",
        aff_size: 19067,
        aff_hash: "646bf3333ac69c23e9d794533ee5241d6f755c359e8fe10a648f87613743d594",
        dic_size: 4356903,
        dic_hash: "4ca3c958b0e5545910999bc246f668840bf8ede3df8e5e6790d05edd5a586c38",
        license: "GPL-2.0 or GPL-3.0",
        version: "2021.12.01",
    },
    HunspellCatalogSpec {
        locale: "de_AT",
        display_name: "German (Austria)",
        language_tag: "de-AT",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "de/de_AT_frami.aff",
        dic_path: "de/de_AT_frami.dic",
        aff_size: 19068,
        aff_hash: "8b428f6215e36e145626e3d150cd0ffe273e1ad9a9ec0a1bbd31ee468ee39edc",
        dic_size: 4359309,
        dic_hash: "d821e0a5a029b66df696c982a4cd55eb792139c33716ccbde364941db2448cbb",
        license: "GPL-2.0 or GPL-3.0",
        version: "2021.12.01",
    },
    HunspellCatalogSpec {
        locale: "de_CH",
        display_name: "German (Switzerland)",
        language_tag: "de-CH",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "de/de_CH_frami.aff",
        dic_path: "de/de_CH_frami.dic",
        aff_size: 19068,
        aff_hash: "d86884be4c3f07e5e08057884856feabf2872b4e2f90a587a11376082bc4126b",
        dic_size: 4358308,
        dic_hash: "80a4df38cdc3e16d2f042f8eba4a99668ab9c075662e4262c62f8bba46c7bd16",
        license: "GPL-2.0 or GPL-3.0",
        version: "2021.12.01",
    },
    HunspellCatalogSpec {
        locale: "it_IT",
        display_name: "Italian",
        language_tag: "it-IT",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "it_IT/it_IT.aff",
        dic_path: "it_IT/it_IT.dic",
        aff_size: 70054,
        aff_hash: "951afaa19272f13555b8823e8bcf9ccf78f8fe1a07835bdfb912ab3e4d537c2b",
        dic_size: 1295083,
        dic_hash: "bae1e3501dcd2a923669592493b3fde6c02aae7c7aab83bf5e5b49077e73dd64",
        license: "GPL-3.0",
        version: "2022.02.01",
    },
    HunspellCatalogSpec {
        locale: "pt_BR",
        display_name: "Portuguese (Brazil)",
        language_tag: "pt-BR",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "pt_BR/pt_BR.aff",
        dic_path: "pt_BR/pt_BR.dic",
        aff_size: 979792,
        aff_hash: "21d8ad2a769a60e17e2b5ea4ef11d4d593a58b9e2a82d642ef82d6a4c5523865",
        dic_size: 4477695,
        dic_hash: "a38bfb26b68ece2834e79fe83e48d5792652970ace12db89d1b9674bf9933183",
        license: "GPL-2.0 or LGPL-2.1",
        version: "2022.04.01",
    },
    HunspellCatalogSpec {
        locale: "pt_PT",
        display_name: "Portuguese (Portugal)",
        language_tag: "pt-PT",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "pt_PT/pt_PT.aff",
        dic_path: "pt_PT/pt_PT.dic",
        aff_size: 95089,
        aff_hash: "975a209fcc892cb382fa5f34a28c391a39668661ce373ae071287809c5fcae24",
        dic_size: 1485977,
        dic_hash: "e29ba2d7aa8a2ad43e9cb46ac6473064b661545c87002aea90e18899d98d3cc9",
        license: "GPL-2.0 or LGPL-2.1 or MPL-1.1",
        version: "20.10.5.1",
    },
    HunspellCatalogSpec {
        locale: "ca",
        display_name: "Catalan",
        language_tag: "ca-ES",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "ca/dictionaries/ca.aff",
        dic_path: "ca/dictionaries/ca.dic",
        aff_size: 52471,
        aff_hash: "abcca353b16af2d91be51d68899f47e5076a47489d08f696717fbac44074ddb8",
        dic_size: 3086130,
        dic_hash: "4838bb46776f5d82a3823aa7abb17cd00b9dc0c301d1b6d002e1ab6558fa07ca",
        license: "GPL-2.0 or LGPL-2.1",
        version: "3.0.8",
    },
    HunspellCatalogSpec {
        locale: "ca_valencia",
        display_name: "Catalan (Valencia)",
        language_tag: "ca-ES-valencia",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "ca/dictionaries/ca-valencia.aff",
        dic_path: "ca/dictionaries/ca-valencia.dic",
        aff_size: 52680,
        aff_hash: "2e0b44b5dffd1b9b2f1af432f7db43f847f32e0103a91ba961e8652128dc9fad",
        dic_size: 3091032,
        dic_hash: "8f65e295eac2ae5ef8ed6b4d584b1acde0d1d353cadde67aefe8dadd1632b47b",
        license: "GPL-2.0 or LGPL-2.1",
        version: "3.0.8",
    },
    HunspellCatalogSpec {
        locale: "nb_NO",
        display_name: "Norwegian Bokmål",
        language_tag: "nb-NO",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "no/nb_NO.aff",
        dic_path: "no/nb_NO.dic",
        aff_size: 17382,
        aff_hash: "b9e828538222b3580d8adb4660d5bae9bc1fbe42e7c21fd3e01970efed96b4f8",
        dic_size: 9336265,
        dic_hash: "aadaf9ea6b437b4edada54a2084e1c8dc00029addc6dfb4e15637f8e798dacc1",
        license: "CC BY 4.0 / CLARIN PUB+BY / GPL-2.0",
        version: "3.0",
    },
    HunspellCatalogSpec {
        locale: "nn_NO",
        display_name: "Norwegian Nynorsk",
        language_tag: "nn-NO",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "no/nn_NO.aff",
        dic_path: "no/nn_NO.dic",
        aff_size: 13616,
        aff_hash: "454f0bf09e6581ca8e153c245a6136bec15e954f752d930ad32fedeb012ce5de",
        dic_size: 6467674,
        dic_hash: "9173f6b9e943cea8e3a2097b7c1cd67e09a0839cb85dfaad9114d7fc2c313c81",
        license: "CC BY 4.0 / CLARIN PUB+BY / GPL-2.0",
        version: "3.0",
    },
    HunspellCatalogSpec {
        locale: "sr",
        display_name: "Serbian (Cyrillic)",
        language_tag: "sr-Cyrl",
        pattern: "[\\p{Script=Cyrillic}][\\p{Script=Cyrillic}\\p{M}'’\\-]*",
        aff_path: "sr/sr.aff",
        dic_path: "sr/sr.dic",
        aff_size: 901060,
        aff_hash: "068bd94a48136ceb577a5a794097024af6ab7fbd82a6f75cad0531cc3bb92e0a",
        dic_size: 5878745,
        dic_hash: "48f4590eb63c2337a53c5a3b89b9071a80ee0d13d786c639a66744ce53803c20",
        license: "LGPL-3.0 or MPL-2.0 or GPL-3.0",
        version: "2019.04.19",
    },
    HunspellCatalogSpec {
        locale: "sr_Latn",
        display_name: "Serbian (Latin)",
        language_tag: "sr-Latn",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "sr/sr-Latn.aff",
        dic_path: "sr/sr-Latn.dic",
        aff_size: 684540,
        aff_hash: "38b99cae0005ff20b015d829580a0f3533ffabc1f889a54144a74e90069548e6",
        dic_size: 3817505,
        dic_hash: "f51950195e5bd0aaf155d3488517d4dbc4c8fbc772ecbafbf9131e69a257b1ff",
        license: "LGPL-3.0 or MPL-2.0 or GPL-3.0",
        version: "2019.04.19",
    },
    HunspellCatalogSpec {
        locale: "sv_SE",
        display_name: "Swedish (Sweden)",
        language_tag: "sv-SE",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "sv_SE/dictionaries/sv_SE.aff",
        dic_path: "sv_SE/dictionaries/sv_SE.dic",
        aff_size: 18582,
        aff_hash: "97fc1a3cd998f62ba48366ac13398b919a17e991cb69115fa60bb861093406b9",
        dic_size: 3938932,
        dic_hash: "bd44b19cd8c061fb1d2504dc676adc3a68d41a866c99d10c8163fc396049fcad",
        license: "LGPL-3.0",
        version: "2.42",
    },
    HunspellCatalogSpec {
        locale: "sv_FI",
        display_name: "Swedish (Finland)",
        language_tag: "sv-FI",
        pattern: "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
        aff_path: "sv_SE/dictionaries/sv_FI.aff",
        dic_path: "sv_SE/dictionaries/sv_FI.dic",
        aff_size: 18583,
        aff_hash: "cf50fb4860a4b839011e08c580459bb45fe018ca5a4e1c3b80ac69d9e47d31a8",
        dic_size: 2339367,
        dic_hash: "3a2ee52ff2d9cbac633cf2400b3a0afef1804d0c75894b273ee18a8fd397b9d3",
        license: "LGPL-3.0",
        version: "2.42",
    },

];

struct KhmerProvider {
    segmenter: KhmerSegmenter,
}

impl KhmerProvider {
    fn new() -> Result<Self, String> {
        // The visual accuracy policy treats the COENG DA/TA forms that render
        // equivalently as valid, while the practical spelling authority accepts
        // the segmenter's reviewed community lexicon (legacy variants such as
        // `អោយ` and `ឲ្យ`).
        let segmenter = KhmerSegmenter::from_bytes(
            KHMER_DICTIONARY.to_vec(),
            SegmenterConfig {
                spelling_authority: SpellingAuthority::Community,
                ..SegmenterConfig::default()
            },
        )
        .map_err(|error| format!("Failed to load Khmer dictionary: {error}"))?;
        Ok(Self { segmenter })
    }

    fn visual_completions(&self, prefix: &str, limit: usize) -> Vec<String> {
        if prefix.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut completions = Vec::new();
        for candidate in std::iter::once(prefix.to_owned()).chain(coeng_da_ta_variants(prefix)) {
            for suggestion in self.segmenter.complete_word(&candidate, limit) {
                if !completions.iter().any(|word| word == &suggestion.text) {
                    completions.push(suggestion.text);
                    if completions.len() == limit {
                        return completions;
                    }
                }
            }
        }
        completions
    }
}

impl LanguageSegmenter for KhmerProvider {
    fn id(&self) -> &'static str {
        "khmer-segmenter"
    }

    fn display_name(&self) -> &'static str {
        "Khmer"
    }

    fn language_tag(&self) -> &'static str {
        "km"
    }

    fn scripts(&self) -> &[&str] {
        &["Khmr"]
    }

    fn engine(&self) -> &'static str {
        "khmer_segmenter"
    }

    fn support_level(&self) -> &'static str {
        "deep"
    }

    fn provider_type(&self) -> &'static str {
        "deep"
    }

    fn version(&self) -> &'static str {
        "0.3.2"
    }

    fn license(&self) -> &'static str {
        "MIT AND LicenseRef-Khmer-Dictionary-NC"
    }

    fn stability(&self) -> &'static str {
        "experimental"
    }

    fn boundary_mode(&self) -> &'static str {
        "custom-segmenter"
    }

    fn boundary_quality(&self) -> &'static str {
        "dedicated"
    }

    fn supports_corrections(&self) -> bool {
        true
    }

    fn supports_completion(&self) -> bool {
        true
    }

    fn supports_segmentation(&self) -> bool {
        true
    }

    fn has_editing_policy(&self) -> bool {
        true
    }

    fn pattern(&self) -> &'static str {
        "[\u{1780}-\u{17ff}]+"
    }

    fn supports(&self, text: &str) -> bool {
        text.chars()
            .any(|character| ('\u{1780}'..='\u{17ff}').contains(&character))
    }

    fn analyze(&self, text: &str) -> Result<TextAnalysis, String> {
        let analysis = self
            .segmenter
            .analyze_text_with_accuracy(text, SpellcheckProfile::Typing, SpellingAccuracy::Visual)
            .map_err(|error| error.to_string())?;
        let result = &analysis.segmentation;
        let diagnostics = &analysis.diagnostics;
        let normalized = result.normalized();
        let clean_text: String = text
            .chars()
            .filter(|&c| c != '\u{200b}' && c != '\u{200c}' && c != '\u{200d}')
            .collect();
        let normalized_changed = normalized != clean_text;
        let mut byte_to_utf16 = vec![0; text.len() + 1];
        let mut utf16_offset = 0;
        for (byte_offset, character) in text.char_indices() {
            byte_to_utf16[byte_offset] = utf16_offset;
            utf16_offset += character.len_utf16();
        }
        byte_to_utf16[text.len()] = utf16_offset;
        let segments = result.mapped_segments();
        let mut consumed = vec![false; segments.len()];
        let mut tokens = Vec::with_capacity(segments.len());

        // Diagnostics may span multiple segmentation tokens. Preserve that
        // intended-word span so correction requests reach the new API with
        // the same text that it diagnosed.
        for diagnostic in diagnostics {
            for index in segments
                .iter()
                .enumerate()
                .filter(|(_, segment)| {
                    segment.normalized_range.start < diagnostic.range.end
                        && diagnostic.range.start < segment.normalized_range.end
                })
                .map(|(index, _)| index)
            {
                consumed[index] = true;
            }
            tokens.push(SegmentToken {
                text: diagnostic.text.clone(),
                from: byte_to_utf16[diagnostic.source_range.start],
                to: byte_to_utf16[diagnostic.source_range.end],
                known: false,
                known_prefix: false,
            });
        }

        for (index, segment) in segments.iter().enumerate() {
            if consumed[index] {
                continue;
            }
            let token = &normalized[segment.normalized_range.clone()];
            let known = !token
                .chars()
                .any(|character| ('\u{1780}'..='\u{17d3}').contains(&character))
                || self
                    .segmenter
                    .is_spelling_valid_with_accuracy(token, SpellingAccuracy::Visual);
            let known_prefix = known || !self.visual_completions(token, 1).is_empty();
            tokens.push(SegmentToken {
                text: token.to_owned(),
                from: byte_to_utf16[segment.source_range.start],
                to: byte_to_utf16[segment.source_range.end],
                known,
                known_prefix,
            });
        }
        tokens.sort_by_key(|token| (token.from, token.to));
        Ok(TextAnalysis {
            provider: self.id(),
            normalized_changed,
            tokens,
        })
    }

    fn suggestions(&self, word: &str, limit: usize) -> Vec<String> {
        if word.is_empty() || limit == 0 {
            return Vec::new();
        }
        let config = SpellcheckProfile::Typing.config();
        self.segmenter
            .suggest_spelling_with_accuracy(
                word,
                config.max_edit_cost,
                limit,
                SpellingAccuracy::Visual,
            )
            .into_iter()
            .map(|suggestion| suggestion.text)
            .collect()
    }

    fn autocomplete(&self, prefix: &str, limit: usize) -> Vec<String> {
        if prefix.is_empty() || limit == 0 {
            return Vec::new();
        }
        self.visual_completions(prefix, limit)
    }

    fn is_known_word(&self, word: &str) -> bool {
        self.segmenter
            .is_spelling_valid_with_accuracy(word, SpellingAccuracy::Visual)
    }
}

struct CompletionWord {
    normalized: String,
    display: Option<String>,
}

impl CompletionWord {
    fn display(&self) -> &str {
        self.display.as_deref().unwrap_or(&self.normalized)
    }
}

struct EnglishHunspellProvider {
    dictionary: spellbook::Dictionary,
    completion_words: Vec<CompletionWord>,
    known_stems: HashSet<String>,
}

fn preprocess_aff(aff: &str) -> String {
    let clean_count = |s: &str| -> String {
        let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            s.to_string()
        } else {
            digits
        }
    };

    struct LineInfo {
        original: String,
        parts: Vec<String>,
    }

    let mut line_infos = Vec::new();
    for line in aff.lines() {
        let parts: Vec<String> = line.split_whitespace().map(|s| s.to_string()).collect();
        line_infos.push(LineInfo {
            original: line.to_string(),
            parts,
        });
    }

    let mut i = 0;
    while i < line_infos.len() {
        if line_infos[i].parts.len() >= 4
            && (line_infos[i].parts[0] == "SFX" || line_infos[i].parts[0] == "PFX")
        {
            let kind = line_infos[i].parts[0].clone();
            let flag = line_infos[i].parts[1].clone();
            let option = line_infos[i].parts[2].clone();
            if option == "Y" || option == "N" {
                let mut actual_count = 0;
                let mut j = i + 1;
                while j < line_infos.len() {
                    let next_parts = &line_infos[j].parts;
                    if next_parts.len() >= 2 && next_parts[0] == kind && next_parts[1] == flag {
                        if next_parts.len() >= 4 && (next_parts[2] == "Y" || next_parts[2] == "N") {
                            break;
                        }
                        actual_count += 1;
                    } else if next_parts.len() > 0
                        && (next_parts[0] == "SFX"
                            || next_parts[0] == "PFX"
                            || next_parts[0] == "REP"
                            || next_parts[0] == "MAP"
                            || next_parts[0] == "KEY"
                            || next_parts[0] == "TRY")
                    {
                        break;
                    }
                    j += 1;
                }
                let mut rebuilt = format!("{}\t{}\t{}\t{}", kind, flag, option, actual_count);
                for part in &line_infos[i].parts[4..] {
                    rebuilt.push_str(&format!("\t{}", part));
                }
                line_infos[i].original = rebuilt;
            } else {
                if line_infos[i].parts.len() >= 5 {
                    let cond = &line_infos[i].parts[4];
                    if cond.contains(']') && !cond.contains('[') {
                        let corrected_cond = format!("[{}", cond);
                        let mut rebuilt =
                            format!("{}\t{}\t{}\t{}", kind, flag, option, line_infos[i].parts[3]);
                        rebuilt.push_str(&format!("\t{}", corrected_cond));
                        for part in &line_infos[i].parts[5..] {
                            rebuilt.push_str(&format!("\t{}", part));
                        }
                        line_infos[i].original = rebuilt;
                    }
                }
            }
        } else if line_infos[i].parts.len() >= 2
            && (line_infos[i].parts[0] == "REP" || line_infos[i].parts[0] == "MAP")
        {
            let kind = line_infos[i].parts[0].clone();
            let mut actual_count = 0;
            let mut j = i + 1;
            while j < line_infos.len() {
                let next_parts = &line_infos[j].parts;
                if next_parts.len() >= 2 && next_parts[0] == kind {
                    actual_count += 1;
                } else if next_parts.len() > 0
                    && (next_parts[0] == "SFX"
                        || next_parts[0] == "PFX"
                        || next_parts[0] == "REP"
                        || next_parts[0] == "MAP"
                        || next_parts[0] == "KEY"
                        || next_parts[0] == "TRY")
                {
                    break;
                }
                j += 1;
            }
            let mut rebuilt = format!("{}\t{}", kind, actual_count);
            for part in &line_infos[i].parts[2..] {
                rebuilt.push_str(&format!("\t{}", part));
            }
            line_infos[i].original = rebuilt;
        } else if line_infos[i].parts.len() >= 2
            && (line_infos[i].parts[0] == "KEY" || line_infos[i].parts[0] == "TRY")
        {
            let kind = line_infos[i].parts[0].clone();
            let cleaned = clean_count(&line_infos[i].parts[1]);
            let mut rebuilt = format!("{}\t{}", kind, cleaned);
            for part in &line_infos[i].parts[2..] {
                rebuilt.push_str(&format!("\t{}", part));
            }
            line_infos[i].original = rebuilt;
        }
        i += 1;
    }

    line_infos
        .into_iter()
        .map(|info| info.original)
        .collect::<Vec<_>>()
        .join("\n")
}

#[allow(dead_code)]
struct GenericHunspellProvider {
    id: &'static str,
    display_name: &'static str,
    language_tag: &'static str,
    scripts: Vec<&'static str>,
    pattern: &'static str,
    dictionary: spellbook::Dictionary,
    completion_words: Vec<CompletionWord>,
    known_stems: HashSet<String>,
    version: &'static str,
    license: &'static str,
    word_segmenter: Option<WordSegmenterBorrowed<'static>>,
}

impl GenericHunspellProvider {
    fn new(
        locale: &str,
        display_name: &str,
        language_tag: &str,
        pattern: &str,
        aff: &str,
        dic: &str,
        version: &str,
        license: &str,
    ) -> Result<Self, String> {
        let preprocessed = preprocess_aff(aff);
        let dictionary = spellbook::Dictionary::new(&preprocessed, dic)
            .map_err(|error| format!("Failed to load {locale} dictionary: {error}"))?;
        let is_lao = language_tag.split('-').next() == Some("lo");
        let mut completion_words: Vec<CompletionWord> = dic
            .lines()
            .skip(1)
            .filter_map(hunspell_dic_stem)
            .filter(|word| {
                is_generic_completion_word(word) || (is_lao && is_lao_dictionary_word(word))
            })
            .filter_map(|word| completion_word(word, normalize_generic_word))
            .collect();
        completion_words.sort_by(|left, right| left.normalized.cmp(&right.normalized));
        completion_words.dedup_by(|left, right| left.normalized == right.normalized);
        let known_stems = completion_words
            .iter()
            .map(|word| word.normalized.clone())
            .collect();
        Ok(Self {
            id: Box::leak(format!("hunspell:{locale}").into_boxed_str()),
            display_name: Box::leak(display_name.to_owned().into_boxed_str()),
            language_tag: Box::leak(language_tag.to_owned().into_boxed_str()),
            scripts: vec![script_for_language_tag(language_tag)],
            pattern: Box::leak(pattern.to_owned().into_boxed_str()),
            dictionary,
            completion_words,
            known_stems,
            version: Box::leak(version.to_owned().into_boxed_str()),
            license: Box::leak(license.to_owned().into_boxed_str()),
            word_segmenter: is_lao
                .then(|| WordSegmenter::new_dictionary(WordBreakInvariantOptions::default())),
        })
    }

    fn push_token(
        &self,
        text: &str,
        from_byte: usize,
        to_byte: usize,
        from_utf16: usize,
        to_utf16: usize,
        tokens: &mut Vec<SegmentToken>,
    ) {
        let word = &text[from_byte..to_byte];
        if (word.chars().count() <= 1 && self.word_segmenter.is_none())
            || !word
                .chars()
                .any(|character| character_matches_language_tag(character, self.language_tag))
            || should_skip_generic_token(text, from_byte, to_byte)
        {
            return;
        }
        let normalized = normalize_generic_word(word);
        let known = self.dictionary.check(word)
            || (is_case_variant_accepted(word) && self.dictionary.check(&normalized));
        tokens.push(SegmentToken {
            text: normalized.clone(),
            from: from_utf16,
            to: to_utf16,
            known,
            known_prefix: known || self.has_prefix(&normalized),
        });
    }

    fn has_prefix(&self, prefix: &str) -> bool {
        let prefix = normalize_generic_word(prefix);
        if prefix.chars().count() < 2 {
            return false;
        }
        let index = self
            .completion_words
            .partition_point(|candidate| candidate.normalized.as_str() < prefix.as_str());
        self.completion_words
            .get(index)
            .is_some_and(|candidate| candidate.normalized.starts_with(&prefix))
    }
}

impl LanguageSegmenter for GenericHunspellProvider {
    fn id(&self) -> &'static str {
        self.id
    }

    fn display_name(&self) -> &'static str {
        self.display_name
    }

    fn language_tag(&self) -> &'static str {
        self.language_tag
    }

    fn scripts(&self) -> &[&str] {
        &self.scripts
    }

    fn engine(&self) -> &'static str {
        if self.word_segmenter.is_some() {
            "spellbook+icu4x"
        } else {
            "spellbook"
        }
    }

    fn support_level(&self) -> &'static str {
        if self.supports_completion() {
            "enhanced"
        } else {
            "basic"
        }
    }

    fn provider_type(&self) -> &'static str {
        if self.word_segmenter.is_some() {
            "dictionary-plus-tokenizer"
        } else {
            "dictionary-only"
        }
    }

    fn version(&self) -> &'static str {
        self.version
    }

    fn license(&self) -> &'static str {
        self.license
    }

    fn boundary_mode(&self) -> &'static str {
        if self.word_segmenter.is_some() {
            "icu4x-dictionary"
        } else {
            "unicode-word"
        }
    }

    fn boundary_quality(&self) -> &'static str {
        if self.word_segmenter.is_some() {
            "dedicated"
        } else {
            "general"
        }
    }

    fn stability(&self) -> &'static str {
        if self.word_segmenter.is_some() {
            "experimental"
        } else {
            "stable"
        }
    }

    fn supports_completion(&self) -> bool {
        generic_hunspell_supports_completion(self.language_tag)
    }

    fn supports_segmentation(&self) -> bool {
        self.word_segmenter.is_some()
    }

    fn pattern(&self) -> &'static str {
        self.pattern
    }

    fn supports(&self, text: &str) -> bool {
        text.chars()
            .any(|character| character_matches_language_tag(character, self.language_tag))
    }

    fn analyze(&self, text: &str) -> Result<TextAnalysis, String> {
        if let Some(segmenter) = self.word_segmenter {
            let byte_to_utf16 = byte_to_utf16_offsets(text);
            let boundaries: Vec<usize> = segmenter.segment_str(text).collect();
            let mut tokens = Vec::new();
            for boundary in boundaries.windows(2) {
                let from_byte = boundary[0];
                let to_byte = boundary[1];
                self.push_token(
                    text,
                    from_byte,
                    to_byte,
                    byte_to_utf16[from_byte],
                    byte_to_utf16[to_byte],
                    &mut tokens,
                );
            }
            return Ok(TextAnalysis {
                provider: self.id(),
                normalized_changed: false,
                tokens,
            });
        }
        let mut tokens = Vec::new();
        let mut start = None::<(usize, usize)>;
        let mut current_utf16 = 0;
        for (byte_index, character) in text.char_indices() {
            let is_word = is_generic_token_char(character);
            match (start, is_word) {
                (None, true) => start = Some((byte_index, current_utf16)),
                (Some((from_byte, from_utf16)), false) => {
                    self.push_token(
                        text,
                        from_byte,
                        byte_index,
                        from_utf16,
                        current_utf16,
                        &mut tokens,
                    );
                    start = None;
                }
                _ => {}
            }
            current_utf16 += character.len_utf16();
        }
        if let Some((from_byte, from_utf16)) = start {
            self.push_token(
                text,
                from_byte,
                text.len(),
                from_utf16,
                current_utf16,
                &mut tokens,
            );
        }
        Ok(TextAnalysis {
            provider: self.id(),
            normalized_changed: false,
            tokens,
        })
    }

    fn suggestions(&self, word: &str, limit: usize) -> Vec<String> {
        if word.trim().is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut output = Vec::new();
        self.dictionary.suggest(word, &mut output);
        output.truncate(limit);
        output
    }

    fn is_known_word(&self, word: &str) -> bool {
        self.dictionary.check(word) || self.known_stems.contains(&normalize_generic_word(word))
    }

    fn autocomplete(&self, prefix: &str, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let normalized = normalize_generic_word(prefix);
        if normalized.chars().count() < 2 {
            return Vec::new();
        }
        let index = self
            .completion_words
            .partition_point(|candidate| candidate.normalized.as_str() < normalized.as_str());
        self.completion_words
            .iter()
            .skip(index)
            .take_while(|candidate| candidate.normalized.starts_with(&normalized))
            .filter(|candidate| candidate.normalized.as_str() != normalized.as_str())
            .take(limit)
            .map(|candidate| candidate.display().to_string())
            .collect()
    }
}

impl EnglishHunspellProvider {
    fn new() -> Result<Self, String> {
        let dictionary = spellbook::Dictionary::new(EN_US_AFF, EN_US_DIC)
            .map_err(|error| format!("Failed to load en_US dictionary: {error}"))?;
        let mut completion_words: Vec<CompletionWord> = EN_US_DIC
            .lines()
            .skip(1)
            .filter_map(hunspell_dic_stem)
            .filter(|word| is_completion_word(word))
            .filter_map(|word| completion_word(word, normalize_english_word))
            .collect();
        completion_words.sort_by(|left, right| left.normalized.cmp(&right.normalized));
        completion_words.dedup_by(|left, right| left.normalized == right.normalized);
        let known_stems = completion_words
            .iter()
            .map(|word| word.normalized.clone())
            .collect();
        Ok(Self {
            dictionary,
            completion_words,
            known_stems,
        })
    }

    fn has_prefix(&self, prefix: &str) -> bool {
        let prefix = normalize_english_word(prefix);
        if prefix.len() < 2 {
            return false;
        }
        let index = self
            .completion_words
            .partition_point(|candidate| candidate.normalized.as_str() < prefix.as_str());
        self.completion_words
            .get(index)
            .is_some_and(|candidate| candidate.normalized.starts_with(&prefix))
    }

    fn should_skip_token(&self, text: &str, from: usize, to: usize) -> bool {
        let word = &text[from..to];
        if word.len() <= 1 {
            return true;
        }
        if word.contains('_') || word.chars().any(|c| c.is_ascii_digit()) {
            return true;
        }
        let previous = text[..from].chars().next_back();
        if matches!(previous, Some('#' | '@' | '_' | '\\')) {
            return true;
        }
        if matches!(previous, Some('.')) && text[..from].ends_with("..") {
            return true;
        }
        let next = text[to..].chars().next();
        if matches!(next, Some('@')) || looks_like_url_context(text, from, to) {
            return true;
        }
        if is_inside_typst_code_string(text, from, to) {
            return true;
        }
        false
    }
}

impl LanguageSegmenter for EnglishHunspellProvider {
    fn id(&self) -> &'static str {
        "hunspell:en_US"
    }

    fn display_name(&self) -> &'static str {
        "English (US)"
    }

    fn language_tag(&self) -> &'static str {
        "en-US"
    }

    fn scripts(&self) -> &[&str] {
        &["Latn"]
    }

    fn engine(&self) -> &'static str {
        "spellbook"
    }

    fn support_level(&self) -> &'static str {
        "enhanced"
    }

    fn provider_type(&self) -> &'static str {
        "dictionary-only"
    }

    fn version(&self) -> &'static str {
        "1.0.0"
    }

    fn license(&self) -> &'static str {
        "Public Domain / MIT / BSD"
    }

    fn boundary_mode(&self) -> &'static str {
        "unicode-word"
    }

    fn boundary_quality(&self) -> &'static str {
        "tested"
    }

    fn supports_completion(&self) -> bool {
        true
    }

    fn pattern(&self) -> &'static str {
        "[A-Za-z][A-Za-z'’\\-]*"
    }

    fn supports(&self, text: &str) -> bool {
        text.chars()
            .any(|character| character.is_ascii_alphabetic())
    }

    fn analyze(&self, text: &str) -> Result<TextAnalysis, String> {
        let mut tokens = Vec::new();
        let mut start = None::<(usize, usize)>;
        let mut current_utf16 = 0;
        for (byte_index, character) in text.char_indices() {
            let is_word = is_english_token_char(character);
            match (start, is_word) {
                (None, true) => start = Some((byte_index, current_utf16)),
                (Some((from_byte, from_utf16)), false) => {
                    self.push_token(
                        text,
                        from_byte,
                        byte_index,
                        from_utf16,
                        current_utf16,
                        &mut tokens,
                    );
                    start = None;
                }
                _ => {}
            }
            current_utf16 += character.len_utf16();
        }
        if let Some((from_byte, from_utf16)) = start {
            self.push_token(
                text,
                from_byte,
                text.len(),
                from_utf16,
                current_utf16,
                &mut tokens,
            );
        }
        Ok(TextAnalysis {
            provider: self.id(),
            normalized_changed: false,
            tokens,
        })
    }

    fn suggestions(&self, word: &str, limit: usize) -> Vec<String> {
        if word.trim().is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut output = Vec::new();
        self.dictionary.suggest(word, &mut output);
        output.truncate(limit);
        output
    }

    fn is_known_word(&self, word: &str) -> bool {
        self.dictionary.check(word) || self.known_stems.contains(&normalize_english_word(word))
    }

    fn autocomplete(&self, prefix: &str, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let normalized = normalize_english_word(prefix);
        if normalized.len() < 2 {
            return Vec::new();
        }
        let index = self
            .completion_words
            .partition_point(|candidate| candidate.normalized.as_str() < normalized.as_str());
        self.completion_words
            .iter()
            .skip(index)
            .take_while(|candidate| candidate.normalized.starts_with(&normalized))
            .filter(|candidate| candidate.normalized.as_str() != normalized.as_str())
            .take(limit)
            .map(|candidate| candidate.display().to_string())
            .collect()
    }
}

impl EnglishHunspellProvider {
    fn push_token(
        &self,
        text: &str,
        from_byte: usize,
        to_byte: usize,
        from_utf16: usize,
        to_utf16: usize,
        tokens: &mut Vec<SegmentToken>,
    ) {
        let original_from_byte = from_byte;
        let original_to_byte = to_byte;
        let (trimmed_from_byte, trimmed_to_byte) = trim_english_token(text, from_byte, to_byte);
        if trimmed_from_byte >= trimmed_to_byte
            || self.should_skip_token(text, trimmed_from_byte, trimmed_to_byte)
        {
            return;
        }
        let word = &text[trimmed_from_byte..trimmed_to_byte];
        let normalized = normalize_english_word(word);
        let trim_start_utf16 = text[original_from_byte..trimmed_from_byte]
            .encode_utf16()
            .count();
        let trim_end_utf16 = text[trimmed_to_byte..original_to_byte]
            .encode_utf16()
            .count();
        let known = self.dictionary.check(word)
            || (is_case_variant_accepted(word) && self.dictionary.check(&normalized));
        tokens.push(SegmentToken {
            text: normalized.clone(),
            from: from_utf16 + trim_start_utf16,
            to: to_utf16 - trim_end_utf16,
            known,
            known_prefix: known || self.has_prefix(&normalized),
        });
    }
}

fn hunspell_dic_stem(line: &str) -> Option<&str> {
    let value = line.trim();
    if value.is_empty() || value.starts_with('#') {
        return None;
    }
    let stem = value
        .split_once('/')
        .map(|(stem, _)| stem)
        .unwrap_or(value)
        .split_whitespace()
        .next()
        .unwrap_or("");
    (!stem.is_empty()).then_some(stem)
}

fn is_completion_word(word: &str) -> bool {
    word.len() >= 2
        && word
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '\'' | '’' | '-'))
        && word.chars().any(|c| c.is_ascii_alphabetic())
}

fn is_generic_completion_word(word: &str) -> bool {
    word.chars().count() >= 2
        && word
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'))
        && word.chars().any(char::is_alphabetic)
}

fn is_lao_dictionary_word(word: &str) -> bool {
    word.chars().count() >= 2
        && word.chars().all(|character| {
            ('\u{0e80}'..='\u{0eff}').contains(&character)
                || matches!(character, '\'' | '\u{2019}' | '-')
        })
        && word
            .chars()
            .any(|character| ('\u{0e80}'..='\u{0eff}').contains(&character))
}

fn is_generic_token_char(character: char) -> bool {
    character.is_alphabetic() || matches!(character, '\'' | '’' | '-')
}

fn normalize_generic_word(word: &str) -> String {
    word.to_lowercase()
}

/// Accept lowercase, Title Case, and ALL CAPS as case variants of a known
/// word. Other mixed-case spellings must exist in the dictionary exactly.
fn is_case_variant_accepted(word: &str) -> bool {
    let letters = word
        .chars()
        .filter(|character| character.is_uppercase() || character.is_lowercase())
        .collect::<Vec<_>>();
    letters.is_empty()
        || letters.iter().all(|letter| letter.is_lowercase())
        || letters.iter().all(|letter| letter.is_uppercase())
        || (letters[0].is_uppercase() && letters[1..].iter().all(|letter| letter.is_lowercase()))
}

fn completion_word(word: &str, normalize: fn(&str) -> String) -> Option<CompletionWord> {
    let normalized = normalize(word);
    (!normalized.is_empty()).then(|| CompletionWord {
        display: (normalized != word).then(|| word.to_string()),
        normalized,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionCasing {
    Preserve,
    Title,
    Upper,
}

fn completion_casing(prefix: &str) -> CompletionCasing {
    let letters = prefix
        .chars()
        .filter(|character| character.is_uppercase() || character.is_lowercase())
        .collect::<Vec<_>>();
    match (letters.first(), letters.get(1)) {
        (Some(first), Some(second)) if first.is_uppercase() && second.is_uppercase() => {
            CompletionCasing::Upper
        }
        (Some(first), Some(second)) if first.is_uppercase() && second.is_lowercase() => {
            CompletionCasing::Title
        }
        (Some(first), None) if first.is_uppercase() => CompletionCasing::Title,
        _ => CompletionCasing::Preserve,
    }
}

fn apply_completion_casing(prefix: &str, word: &str) -> String {
    match completion_casing(prefix) {
        CompletionCasing::Preserve => word.to_string(),
        CompletionCasing::Title => title_case_completion(word),
        CompletionCasing::Upper => word.to_uppercase(),
    }
}

fn title_case_completion(word: &str) -> String {
    let mut first_cased = false;
    let mut later_uppercase = false;
    let mut result = String::with_capacity(word.len());
    for character in word.chars() {
        if character.is_uppercase() || character.is_lowercase() {
            if !first_cased {
                first_cased = true;
                result.extend(character.to_uppercase());
            } else {
                later_uppercase |= character.is_uppercase();
                result.push(character);
            }
        } else {
            result.push(character);
        }
    }
    if later_uppercase {
        word.to_string()
    } else {
        result
    }
}

fn character_matches_language_tag(character: char, language_tag: &str) -> bool {
    let language = language_tag.split('-').next().unwrap_or(language_tag);
    match language {
        "ar" => {
            ('\u{0600}'..='\u{06ff}').contains(&character)
                || ('\u{0750}'..='\u{077f}').contains(&character)
                || ('\u{08a0}'..='\u{08ff}').contains(&character)
        }
        "bn" => ('\u{0980}'..='\u{09ff}').contains(&character),
        "bo" => ('\u{0f00}'..='\u{0fff}').contains(&character),
        "gu" => ('\u{0a80}'..='\u{0aff}').contains(&character),
        "he" => ('\u{0590}'..='\u{05ff}').contains(&character),
        "hi" | "mr" | "ne" => ('\u{0900}'..='\u{097f}').contains(&character),
        "lo" => ('\u{0e80}'..='\u{0eff}').contains(&character),
        "pa" => ('\u{0a00}'..='\u{0a7f}').contains(&character),
        "si" => ('\u{0d80}'..='\u{0dff}').contains(&character),
        "ta" => ('\u{0b80}'..='\u{0bff}').contains(&character),
        "te" => ('\u{0c00}'..='\u{0c7f}').contains(&character),
        "th" => ('\u{0e00}'..='\u{0e7f}').contains(&character),
        "sr" if script_for_language_tag(language_tag) == "Cyrl" => {
            ('\u{0400}'..='\u{04ff}').contains(&character)
        }
        _ => {
            character.is_alphabetic()
                && (character.is_ascii()
                    || ('\u{00c0}'..='\u{024f}').contains(&character)
                    || ('\u{1e00}'..='\u{1eff}').contains(&character))
        }
    }
}

fn script_for_language_tag(language_tag: &str) -> &'static str {
    let mut parts = language_tag.split('-');
    let language = parts.next().unwrap_or(language_tag);
    if let Some(script) = parts.next() {
        if script.eq_ignore_ascii_case("Latn") {
            return "Latn";
        }
        if script.eq_ignore_ascii_case("Cyrl") {
            return "Cyrl";
        }
    }
    match language {
        "ar" => "Arab",
        "bn" => "Beng",
        "bo" => "Tibt",
        "gu" => "Gujr",
        "he" => "Hebr",
        "hi" | "mr" | "ne" => "Deva",
        "lo" => "Laoo",
        "pa" => "Guru",
        "si" => "Sinh",
        "sr" => "Cyrl",
        "ta" => "Taml",
        "te" => "Telu",
        "th" => "Thai",
        _ => "Latn",
    }
}

fn should_skip_generic_token(text: &str, from: usize, to: usize) -> bool {
    let word = &text[from..to];
    if word.contains('_') || word.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    let previous = text[..from].chars().next_back();
    if matches!(previous, Some('#' | '@' | '_' | '\\')) {
        return true;
    }
    let next = text[to..].chars().next();
    matches!(next, Some('@')) || looks_like_url_context(text, from, to)
}

fn hunspell_install_root(data_dir: &Path) -> PathBuf {
    data_dir.join("dictionaries").join("hunspell")
}

fn khmer_provider_capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        schema_version: PROVIDER_CAPABILITY_SCHEMA_VERSION,
        id: "khmer-segmenter".to_string(),
        pattern: "[\u{1780}-\u{17ff}]+".to_string(),
        display_name: "Khmer".to_string(),
        language_tag: "km".to_string(),
        scripts: vec!["Khmr".to_string()],
        engine: "khmer_segmenter".to_string(),
        support_level: "deep".to_string(),
        stability: "experimental".to_string(),
        boundary_mode: "custom-segmenter".to_string(),
        boundary_quality: "dedicated".to_string(),
        correction_quality: "intended-word".to_string(),
        supports_spellcheck: true,
        supports_corrections: true,
        supports_completion: true,
        supports_segmentation: true,
        supports_custom_dictionary: true,
        has_editing_policy: true,
        provider_type: "deep".to_string(),
        version: "0.3.2".to_string(),
        license: "MIT AND LicenseRef-Khmer-Dictionary-NC".to_string(),
    }
}

fn english_us_provider_capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        schema_version: PROVIDER_CAPABILITY_SCHEMA_VERSION,
        id: "hunspell:en_US".to_string(),
        pattern: "[A-Za-z][A-Za-z'â€™\\-]*".to_string(),
        display_name: "English (US)".to_string(),
        language_tag: "en-US".to_string(),
        scripts: vec!["Latn".to_string()],
        engine: "spellbook".to_string(),
        support_level: "enhanced".to_string(),
        stability: "stable".to_string(),
        boundary_mode: "unicode-word".to_string(),
        boundary_quality: "tested".to_string(),
        correction_quality: "dictionary".to_string(),
        supports_spellcheck: true,
        supports_corrections: true,
        supports_completion: true,
        supports_segmentation: false,
        supports_custom_dictionary: true,
        has_editing_policy: false,
        provider_type: "dictionary-only".to_string(),
        version: "1.0.0".to_string(),
        license: "Public Domain / MIT / BSD".to_string(),
    }
}

fn generic_hunspell_supports_completion(language_tag: &str) -> bool {
    script_uses_capital_letters(script_for_language_tag(language_tag))
        || language_tag.split('-').next() == Some("lo")
}

/// Scripts whose Unicode case mappings distinguish capital and lowercase
/// letters. Caseless scripts keep their dictionary case unchanged.
fn script_uses_capital_letters(script: &str) -> bool {
    matches!(script, "Latn" | "Cyrl" | "Grek" | "Armn")
}

fn generic_hunspell_provider_capabilities(spec: &HunspellCatalogSpec) -> ProviderCapabilities {
    let has_dedicated_tokenizer = spec.language_tag.split('-').next() == Some("lo");
    let supports_completion = generic_hunspell_supports_completion(spec.language_tag);
    ProviderCapabilities {
        schema_version: PROVIDER_CAPABILITY_SCHEMA_VERSION,
        id: format!("hunspell:{}", spec.locale),
        pattern: spec.pattern.to_string(),
        display_name: spec.display_name.to_string(),
        language_tag: spec.language_tag.to_string(),
        scripts: vec![script_for_language_tag(spec.language_tag).to_string()],
        engine: if has_dedicated_tokenizer {
            "spellbook+icu4x"
        } else {
            "spellbook"
        }
        .to_string(),
        support_level: if supports_completion {
            "enhanced"
        } else {
            "basic"
        }
        .to_string(),
        stability: if has_dedicated_tokenizer {
            "experimental"
        } else {
            "stable"
        }
        .to_string(),
        boundary_mode: if has_dedicated_tokenizer {
            "icu4x-dictionary"
        } else {
            "unicode-word"
        }
        .to_string(),
        boundary_quality: if has_dedicated_tokenizer {
            "dedicated"
        } else {
            "general"
        }
        .to_string(),
        correction_quality: "dictionary".to_string(),
        supports_spellcheck: true,
        supports_corrections: true,
        supports_completion,
        supports_segmentation: has_dedicated_tokenizer,
        supports_custom_dictionary: true,
        has_editing_policy: false,
        provider_type: if has_dedicated_tokenizer {
            "dictionary-plus-tokenizer"
        } else {
            "dictionary-only"
        }
        .to_string(),
        version: spec.version.to_string(),
        license: spec.license.to_string(),
    }
}

fn find_hunspell_spec(locale: &str) -> Option<&'static HunspellCatalogSpec> {
    HUNSPELL_CATALOG
        .iter()
        .find(|spec| spec.locale.eq_ignore_ascii_case(locale))
}

fn is_hunspell_installed(data_dir: &Path, locale: &str) -> bool {
    let locale_dir = hunspell_install_root(data_dir).join(locale);
    locale_dir.join(format!("{locale}.aff")).exists()
        && locale_dir.join(format!("{locale}.dic")).exists()
}

fn catalog_entry(data_dir: Option<&Path>, spec: &HunspellCatalogSpec) -> HunspellCatalogEntry {
    let has_dedicated_tokenizer = spec.language_tag.split('-').next() == Some("lo");
    let supports_completion = generic_hunspell_supports_completion(spec.language_tag);
    HunspellCatalogEntry {
        schema_version: PROVIDER_CAPABILITY_SCHEMA_VERSION,
        id: format!("hunspell:{}", spec.locale),
        locale: spec.locale.to_string(),
        display_name: spec.display_name.to_string(),
        language_tag: spec.language_tag.to_string(),
        scripts: vec![script_for_language_tag(spec.language_tag).to_string()],
        installed: data_dir.is_some_and(|dir| is_hunspell_installed(dir, spec.locale)),
        bundled: false,
        source: "LibreOffice dictionaries".to_string(),
        support_level: if supports_completion {
            "enhanced"
        } else {
            "basic"
        }
        .to_string(),
        stability: if has_dedicated_tokenizer {
            "experimental"
        } else {
            "stable"
        }
        .to_string(),
        boundary_mode: if has_dedicated_tokenizer {
            "icu4x-dictionary"
        } else {
            "unicode-word"
        }
        .to_string(),
        boundary_quality: if has_dedicated_tokenizer {
            "dedicated"
        } else {
            "general"
        }
        .to_string(),
        correction_quality: "dictionary".to_string(),
        supports_spellcheck: true,
        supports_corrections: true,
        supports_completion,
        supports_segmentation: has_dedicated_tokenizer,
        supports_custom_dictionary: true,
        has_editing_policy: false,
        provider_type: if has_dedicated_tokenizer {
            "dictionary-plus-tokenizer"
        } else {
            "dictionary-only"
        }
        .to_string(),
        download_size: spec.aff_size + spec.dic_size,
        license: spec.license.to_string(),
        version: spec.version.to_string(),
        checksum: spec.dic_hash.to_string(),
    }
}

async fn download_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let response = reqwest::get(url)
        .await
        .map_err(|error| format!("Failed to download {url}: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{url} returned {status}"));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("Failed to read {url}: {error}"))?;
    if bytes.len() > max_bytes {
        return Err(format!("{url} is too large."));
    }
    Ok(bytes.to_vec())
}

fn is_english_token_char(character: char) -> bool {
    character.is_ascii_alphabetic() || matches!(character, '\'' | '’' | '-')
}

fn trim_english_token(text: &str, mut from: usize, mut to: usize) -> (usize, usize) {
    while from < to {
        let Some(character) = text[from..to].chars().next() else {
            break;
        };
        if character.is_ascii_alphabetic() {
            break;
        }
        from += character.len_utf8();
    }
    while from < to {
        let Some(character) = text[from..to].chars().next_back() else {
            break;
        };
        if character.is_ascii_alphabetic() {
            break;
        }
        to -= character.len_utf8();
    }
    (from, to)
}

fn normalize_english_word(word: &str) -> String {
    word.replace('’', "'").to_ascii_lowercase()
}

fn looks_like_url_context(text: &str, from: usize, to: usize) -> bool {
    let line_start = text[..from].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let line_end = text[to..]
        .find('\n')
        .map(|index| to + index)
        .unwrap_or(text.len());
    let line = &text[line_start..line_end];
    let local_from = from - line_start;
    let before = &line[..local_from];
    before.contains("://")
        || before.ends_with("www.")
        || before
            .rsplit_once(' ')
            .is_some_and(|(_, value)| value.contains("://"))
}

fn is_inside_typst_code_string(text: &str, from: usize, to: usize) -> bool {
    let line_start = text[..from].rfind('\n').map(|index| index + 1).unwrap_or(0);
    let line_end = text[to..]
        .find('\n')
        .map(|index| to + index)
        .unwrap_or(text.len());
    let line = &text[line_start..line_end];
    let local_from = from - line_start;
    let local_to = to - line_start;
    let before = &line[..local_from];
    let Some(open_quote) = last_unescaped_quote(before) else {
        return false;
    };
    let after = &line[local_to..];
    let Some(close_quote) = first_unescaped_quote(after) else {
        return false;
    };
    let after_close = after[close_quote + 1..].trim_start();
    before[..open_quote].contains('#') || after_close.starts_with([')', ',', ':', ']'])
}

fn last_unescaped_quote(text: &str) -> Option<usize> {
    text.char_indices()
        .filter(|(index, character)| *character == '"' && !is_escaped_at(text, *index))
        .map(|(index, _)| index)
        .last()
}

fn first_unescaped_quote(text: &str) -> Option<usize> {
    text.char_indices()
        .find(|(index, character)| *character == '"' && !is_escaped_at(text, *index))
        .map(|(index, _)| index)
}

fn is_escaped_at(text: &str, index: usize) -> bool {
    let mut count = 0;
    for character in text[..index].chars().rev() {
        if character != '\\' {
            break;
        }
        count += 1;
    }
    count % 2 == 1
}

#[derive(Clone)]
pub struct SegmentationRegistry {
    providers: Arc<RwLock<Vec<Arc<dyn LanguageSegmenter>>>>,
    data_dir: Arc<RwLock<Option<PathBuf>>>,
}

impl SegmentationRegistry {
    pub fn empty() -> Self {
        Self {
            providers: Arc::new(RwLock::new(Vec::new())),
            data_dir: Arc::new(RwLock::new(None)),
        }
    }

    pub fn new() -> Result<Self, String> {
        Self::new_with_data_dir(None)
    }

    pub fn new_with_data_dir(data_dir: Option<&Path>) -> Result<Self, String> {
        let registry = Self::empty();
        if let Some(data_dir) = data_dir {
            registry.reload_installed(data_dir)?;
        }
        Ok(registry)
    }

    pub fn data_dir(&self) -> Result<Option<PathBuf>, String> {
        self.data_dir
            .read()
            .map(|guard| guard.clone())
            .map_err(|_| "Language provider data-directory lock is poisoned.".to_string())
    }

    pub fn reload_installed(&self, data_dir: &Path) -> Result<(), String> {
        *self
            .data_dir
            .write()
            .map_err(|_| "Language provider data-directory lock is poisoned.".to_string())? =
            Some(data_dir.to_path_buf());
        self.providers
            .write()
            .map_err(|_| "Language provider registry lock is poisoned.".to_string())?
            .retain(|provider| {
                provider.id() == "khmer-segmenter"
                    || provider.id() == "hunspell:en_US"
                    || provider
                        .id()
                        .strip_prefix("hunspell:")
                        .is_some_and(|locale| is_hunspell_installed(data_dir, locale))
            });
        Ok(())
    }

    fn loaded_provider_snapshot(&self) -> Result<Vec<Arc<dyn LanguageSegmenter>>, String> {
        Ok(self
            .providers
            .read()
            .map_err(|_| "Language provider registry lock is poisoned.".to_string())?
            .clone())
    }

    fn ensure_provider(
        &self,
        provider_id: &str,
    ) -> Result<Option<Arc<dyn LanguageSegmenter>>, String> {
        if let Some(provider) = self
            .providers
            .read()
            .map_err(|_| "Language provider registry lock is poisoned.".to_string())?
            .iter()
            .find(|provider| provider.id() == provider_id)
            .cloned()
        {
            return Ok(Some(provider));
        }

        let mut providers = self
            .providers
            .write()
            .map_err(|_| "Language provider registry lock is poisoned.".to_string())?;
        if let Some(provider) = providers
            .iter()
            .find(|provider| provider.id() == provider_id)
            .cloned()
        {
            return Ok(Some(provider));
        }

        let provider: Arc<dyn LanguageSegmenter> = match provider_id {
            "khmer-segmenter" => Arc::new(KhmerProvider::new()?),
            "hunspell:en_US" => Arc::new(EnglishHunspellProvider::new()?),
            _ => {
                let Some(locale) = provider_id.strip_prefix("hunspell:") else {
                    return Ok(None);
                };
                let data_dir = self
                    .data_dir
                    .read()
                    .map_err(|_| "Language provider data-directory lock is poisoned.".to_string())?
                    .clone()
                    .ok_or_else(|| {
                        "Language provider data directory has not been initialized.".to_string()
                    })?;
                if let Some(spec) = find_hunspell_spec(locale) {
                    let locale_dir = hunspell_install_root(&data_dir).join(spec.locale);
                    let aff_path = locale_dir.join(format!("{}.aff", spec.locale));
                    let dic_path = locale_dir.join(format!("{}.dic", spec.locale));
                    if !aff_path.exists() || !dic_path.exists() {
                        return Ok(None);
                    }
                    let (aff, dic) = read_hunspell_dictionary(&locale_dir)?;
                    Arc::new(GenericHunspellProvider::new(
                        spec.locale,
                        spec.display_name,
                        spec.language_tag,
                        spec.pattern,
                        &aff,
                        &dic,
                        spec.version,
                        spec.license,
                    )?)
                } else if let Some(custom) = read_custom_hunspell_metadata(&data_dir, locale) {
                    let locale_dir = hunspell_install_root(&data_dir).join(&custom.locale);
                    let aff_path = locale_dir.join(format!("{}.aff", custom.locale));
                    let dic_path = locale_dir.join(format!("{}.dic", custom.locale));
                    if !aff_path.exists() || !dic_path.exists() {
                        return Ok(None);
                    }
                    let (aff, dic) = read_hunspell_dictionary(&locale_dir)?;
                    Arc::new(GenericHunspellProvider::new(
                        &custom.locale,
                        &custom.display_name,
                        &custom.language_tag,
                        &custom.pattern,
                        &aff,
                        &dic,
                        &custom.version,
                        &custom.license,
                    )?)
                } else {
                    return Ok(None);
                }
            }
        };
        validate_license(provider.id(), provider.license())?;
        providers.push(provider.clone());
        Ok(Some(provider))
    }

    pub fn provider_capabilities(&self) -> Result<Vec<ProviderCapabilities>, String> {
        let mut capabilities = vec![
            khmer_provider_capabilities(),
            english_us_provider_capabilities(),
        ];
        let data_dir = self
            .data_dir
            .read()
            .map_err(|_| "Language provider data-directory lock is poisoned.".to_string())?
            .clone();
        if let Some(data_dir) = data_dir {
            capabilities.extend(
                HUNSPELL_CATALOG
                    .iter()
                    .filter(|spec| is_hunspell_installed(&data_dir, spec.locale))
                    .map(generic_hunspell_provider_capabilities),
            );
            for custom in list_custom_hunspell_metadata(&data_dir) {
                capabilities.push(custom_hunspell_provider_capabilities(&custom));
            }
        }
        for provider in &capabilities {
            validate_license(&provider.id, &provider.license)?;
        }
        Ok(capabilities)
    }

    pub fn suggestions_for(
        &self,
        request: &SuggestionRequest,
    ) -> Result<SuggestionResponse, String> {
        let provider = self.ensure_provider(&request.provider)?;
        let suggestions = if let Some(provider) = provider {
            if provider.supports_corrections() {
                provider.suggestions(&request.word, request.limit.min(50))
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        Ok(SuggestionResponse { suggestions })
    }

    pub fn complete_word(
        &self,
        request: &CompletionRequest,
    ) -> Result<Option<CompletionResponse>, String> {
        let Some(provider) = self.ensure_provider(&request.provider)? else {
            return Ok(None);
        };
        complete_with_provider(provider.as_ref(), request)
    }

    pub fn is_known_word(&self, provider_id: &str, word: &str) -> Result<bool, String> {
        let Some(provider) = self.ensure_provider(provider_id)? else {
            return Ok(false);
        };
        Ok(provider.is_known_word(word))
    }

    pub fn detect_provider_for_text(&self, text: &str) -> Result<Option<String>, String> {
        for capability in self.provider_capabilities()? {
            if capability_supports_text(&capability, text) {
                return Ok(Some(capability.id));
            }
        }
        Ok(None)
    }

    pub fn analyze_ranges(&self, request: AnalyzeRequest) -> Result<AnalyzeResponse, String> {
        let mut candidates = Vec::<ProviderTokenCandidate>::new();
        let mut failures = Vec::<ProviderFailure>::new();
        let mut seen_failures = HashSet::<(String, usize, usize, String)>::new();
        let user_dictionary = request.user_dictionary;

        for chunk in request.chunks {
            let byte_to_utf16 = byte_to_utf16_offsets(&chunk.text);
            let selected_providers: Vec<Arc<dyn LanguageSegmenter>> =
                if let Some(provider_id) = chunk.provider.as_deref() {
                    let provider = self.ensure_provider(provider_id)?.ok_or_else(|| {
                        format!("Unknown or unavailable routed language provider: {provider_id}")
                    })?;
                    vec![provider]
                } else {
                    let mut selected = self
                        .loaded_provider_snapshot()?
                        .into_iter()
                        .filter(|provider| provider.supports(&chunk.text))
                        .collect::<Vec<_>>();
                    for capability in self
                        .provider_capabilities()?
                        .into_iter()
                        .filter(|capability| capability_supports_text(capability, &chunk.text))
                    {
                        if selected
                            .iter()
                            .any(|provider| provider.id() == capability.id)
                        {
                            continue;
                        }
                        if let Some(provider) = self.ensure_provider(&capability.id)? {
                            selected.push(provider);
                        }
                    }
                    selected
                };
            let spans = match chunk.content_mode {
                AnalyzeContentMode::PlainText => vec![(0, chunk.text.len())],
                AnalyzeContentMode::TypstSource => scan_typst_content(&chunk.text)
                    .into_iter()
                    .filter_map(|(state, from, to, _)| {
                        (state == ScanState::MarkupText && from < to).then_some((from, to))
                    })
                    .collect(),
            };
            for (span_from_byte, span_to_byte) in spans {
                let span_text = &chunk.text[span_from_byte..span_to_byte];
                let span_start_utf16 = chunk.start_utf16 + byte_to_utf16[span_from_byte];
                let span_end_utf16 = span_start_utf16 + span_text.encode_utf16().count();
                let utf16_to_byte = utf16_to_byte_boundaries(span_text);

                for provider in selected_providers
                    .iter()
                    .filter(|provider| provider.supports(span_text))
                {
                    let mut analysis = match provider.analyze(span_text) {
                        Ok(analysis) => analysis,
                        Err(message) => {
                            push_provider_failure(
                                &mut failures,
                                &mut seen_failures,
                                provider.id(),
                                span_start_utf16,
                                span_end_utf16,
                                message,
                            );
                            continue;
                        }
                    };
                    if provider.id() == "khmer-segmenter" {
                        apply_khmer_user_dictionary(
                            span_text,
                            &user_dictionary,
                            &mut analysis.tokens,
                        );
                    }

                    for token in analysis.tokens {
                        let Some(source_range) =
                            utf16_byte_range(&utf16_to_byte, token.from, token.to, span_text.len())
                        else {
                            push_provider_failure(
                                &mut failures,
                                &mut seen_failures,
                                provider.id(),
                                span_start_utf16,
                                span_end_utf16,
                                format!(
                                    "returned invalid UTF-16 token range {}..{} for a {}-unit span",
                                    token.from,
                                    token.to,
                                    utf16_to_byte.len().saturating_sub(1)
                                ),
                            );
                            continue;
                        };
                        let source_text = span_text[source_range].to_owned();
                        if source_text.is_empty() || !provider.supports(&source_text) {
                            continue;
                        }
                        candidates.push(ProviderTokenCandidate {
                            priority: provider_priority(provider.as_ref()),
                            provider_id: provider.id().to_owned(),
                            token: EditorToken {
                                provider: provider.id().to_owned(),
                                source_from_utf16: token.from + span_start_utf16,
                                source_to_utf16: token.to + span_start_utf16,
                                source_text,
                                normalized_text: token.text,
                                known: token.known,
                                known_prefix: token.known_prefix,
                            },
                        });
                    }
                }
            }
        }

        Ok(AnalyzeResponse {
            tokens: merge_provider_tokens(candidates),
            failures,
        })
    }
}

fn apply_khmer_user_dictionary(
    text: &str,
    user_dictionary: &[String],
    tokens: &mut Vec<SegmentToken>,
) {
    let byte_to_utf16 = byte_to_utf16_offsets(text);
    let mut matches = user_dictionary
        .iter()
        .filter_map(|word| {
            let word = word.trim();
            (!word.is_empty()
                && word.chars().any(is_khmer_character)
                && word.chars().all(|character| {
                    is_khmer_character(character)
                        || matches!(character, '\u{200b}' | '\u{200c}' | '\u{200d}')
                }))
            .then_some(word)
        })
        .flat_map(|word| {
            text.match_indices(word)
                .map(move |(from, _)| (from, from + word.len(), word))
        })
        .collect::<Vec<_>>();
    matches.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| (right.1 - right.0).cmp(&(left.1 - left.0)))
    });

    let mut accepted = Vec::<(usize, usize, &str)>::new();
    for candidate in matches {
        if accepted
            .iter()
            .any(|(from, to, _)| candidate.0 < *to && *from < candidate.1)
        {
            continue;
        }
        accepted.push(candidate);
    }

    for (from_byte, to_byte, word) in accepted {
        let from = byte_to_utf16[from_byte];
        let to = byte_to_utf16[to_byte];
        tokens.retain(|token| token.to <= from || token.from >= to);
        tokens.push(SegmentToken {
            text: word.to_owned(),
            from,
            to,
            known: true,
            known_prefix: true,
        });
    }
    tokens.sort_by_key(|token| (token.from, token.to));
}

fn is_khmer_character(character: char) -> bool {
    ('\u{1780}'..='\u{17ff}').contains(&character)
}

struct ProviderTokenCandidate {
    priority: u8,
    provider_id: String,
    token: EditorToken,
}

fn capability_supports_text(capability: &ProviderCapabilities, text: &str) -> bool {
    match capability.id.as_str() {
        "khmer-segmenter" => text
            .chars()
            .any(|character| ('\u{1780}'..='\u{17ff}').contains(&character)),
        "hunspell:en_US" => text
            .chars()
            .any(|character| character.is_ascii_alphabetic()),
        _ => text
            .chars()
            .any(|character| character_matches_language_tag(character, &capability.language_tag)),
    }
}

fn provider_priority(provider: &dyn LanguageSegmenter) -> u8 {
    let support = match provider.support_level() {
        "deep" => 30,
        "enhanced" => 20,
        _ => 10,
    };
    let boundary = match provider.boundary_quality() {
        "dedicated" => 3,
        "tested" => 2,
        _ => 1,
    };
    support + boundary
}

fn merge_provider_tokens(mut candidates: Vec<ProviderTokenCandidate>) -> Vec<EditorToken> {
    candidates.sort_by(|left, right| {
        right
            .priority
            .cmp(&left.priority)
            .then_with(|| left.provider_id.cmp(&right.provider_id))
            .then_with(|| {
                left.token
                    .source_from_utf16
                    .cmp(&right.token.source_from_utf16)
            })
            .then_with(|| left.token.source_to_utf16.cmp(&right.token.source_to_utf16))
    });
    let mut accepted = Vec::<EditorToken>::new();
    for candidate in candidates {
        if accepted.iter().any(|existing| {
            existing.source_from_utf16 < candidate.token.source_to_utf16
                && candidate.token.source_from_utf16 < existing.source_to_utf16
        }) {
            continue;
        }
        accepted.push(candidate.token);
    }
    accepted.sort_by(|left, right| {
        left.source_from_utf16
            .cmp(&right.source_from_utf16)
            .then_with(|| left.source_to_utf16.cmp(&right.source_to_utf16))
            .then_with(|| left.provider.cmp(&right.provider))
    });
    accepted
}

fn push_provider_failure(
    failures: &mut Vec<ProviderFailure>,
    seen: &mut HashSet<(String, usize, usize, String)>,
    provider: &str,
    source_from_utf16: usize,
    source_to_utf16: usize,
    message: String,
) {
    let key = (
        provider.to_owned(),
        source_from_utf16,
        source_to_utf16,
        message.clone(),
    );
    if !seen.insert(key) {
        return;
    }
    failures.push(ProviderFailure {
        provider: provider.to_owned(),
        operation: "analyze".to_string(),
        source_from_utf16,
        source_to_utf16,
        message,
    });
}

fn utf16_to_byte_boundaries(text: &str) -> Vec<Option<usize>> {
    let mut map = vec![None; text.encode_utf16().count() + 1];
    let mut utf16_offset = 0;
    for (byte_offset, character) in text.char_indices() {
        map[utf16_offset] = Some(byte_offset);
        utf16_offset += character.len_utf16();
    }
    map[utf16_offset] = Some(text.len());
    map
}

fn utf16_byte_range(
    map: &[Option<usize>],
    from: usize,
    to: usize,
    text_len: usize,
) -> Option<std::ops::Range<usize>> {
    if from >= to {
        return None;
    }
    let start = map.get(from).copied().flatten()?;
    let end = map.get(to).copied().flatten()?;
    (start < end && end <= text_len).then_some(start..end)
}

fn byte_to_utf16_offsets(text: &str) -> Vec<usize> {
    let mut map = vec![0; text.len() + 1];
    let mut utf16_offset = 0;
    for (byte_offset, character) in text.char_indices() {
        for offset in byte_offset..byte_offset + character.len_utf8() {
            map[offset] = utf16_offset;
        }
        utf16_offset += character.len_utf16();
    }
    map[text.len()] = utf16_offset;
    map
}

pub fn default_pattern_for_language_tag(language_tag: &str) -> &'static str {
    let language = language_tag.split('-').next().unwrap_or(language_tag);
    match language {
        "ar" => "[\\u0600-\\u06FF\\u0750-\\u077F\\u08A0-\\u08FF][\\u0600-\\u06FF\\u0750-\\u077F\\u08A0-\\u08FF\\u064B-\\u065F'’\\-]*",
        "bn" => "[\\u0980-\\u09FF][\\u0980-\\u09FF'’\\-]*",
        "bo" => "[\\u0F00-\\u0FFF][\\u0F00-\\u0FFF'’\\-]*",
        "gu" => "[\\u0A80-\\u0AFF][\\u0A80-\\u0AFF'’\\-]*",
        "he" => "[\\u0590-\\u05FF][\\u0590-\\u05FF'’\\-]*",
        "hi" | "mr" | "ne" => "[\\u0900-\\u097F][\\u0900-\\u097F'’\\-]*",
        "lo" => "[\\u0E80-\\u0EFF][\\u0E80-\\u0EFF'’\\-]*",
        "pa" => "[\\u0A00-\\u0A7F][\\u0A00-\\u0A7F'’\\-]*",
        "si" => "[\\u0D80-\\u0DFF][\\u0D80-\\u0DFF'’\\-]*",
        "ta" => "[\\u0B80-\\u0BFF][\\u0B80-\\u0BFF'’\\-]*",
        "te" => "[\\u0C00-\\u0C7F][\\u0C00-\\u0C7F'’\\-]*",
        "th" => "[\\u0E00-\\u0E7F][\\u0E00-\\u0E7F'’\\-]*",
        "sr" if script_for_language_tag(language_tag) == "Cyrl" => {
            "[\\p{Script=Cyrillic}][\\p{Script=Cyrillic}\\p{M}'’\\-]*"
        }
        _ => "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
    }
}

fn custom_hunspell_provider_capabilities(custom: &CustomHunspellMetadata) -> ProviderCapabilities {
    let has_dedicated_tokenizer = custom.language_tag.split('-').next() == Some("lo");
    let supports_completion = generic_hunspell_supports_completion(&custom.language_tag);
    ProviderCapabilities {
        schema_version: PROVIDER_CAPABILITY_SCHEMA_VERSION,
        id: format!("hunspell:{}", custom.locale),
        pattern: custom.pattern.clone(),
        display_name: custom.display_name.clone(),
        language_tag: custom.language_tag.clone(),
        scripts: vec![script_for_language_tag(&custom.language_tag).to_string()],
        engine: if has_dedicated_tokenizer {
            "spellbook+icu4x"
        } else {
            "spellbook"
        }
        .to_string(),
        support_level: if supports_completion {
            "enhanced"
        } else {
            "basic"
        }
        .to_string(),
        stability: if has_dedicated_tokenizer {
            "experimental"
        } else {
            "stable"
        }
        .to_string(),
        boundary_mode: if has_dedicated_tokenizer {
            "icu4x-dictionary"
        } else {
            "unicode-word"
        }
        .to_string(),
        boundary_quality: if has_dedicated_tokenizer {
            "dedicated"
        } else {
            "general"
        }
        .to_string(),
        correction_quality: "dictionary".to_string(),
        supports_spellcheck: true,
        supports_corrections: true,
        supports_completion,
        supports_segmentation: has_dedicated_tokenizer,
        supports_custom_dictionary: true,
        has_editing_policy: false,
        provider_type: if has_dedicated_tokenizer {
            "dictionary-plus-tokenizer"
        } else {
            "dictionary-only"
        }
        .to_string(),
        version: custom.version.clone(),
        license: custom.license.clone(),
    }
}

fn read_custom_hunspell_metadata(data_dir: &Path, locale: &str) -> Option<CustomHunspellMetadata> {
    if find_hunspell_spec(locale).is_some() || locale.eq_ignore_ascii_case("en_US") {
        return None;
    }
    let locale_dir = hunspell_install_root(data_dir).join(locale);
    if !is_hunspell_installed(data_dir, locale) {
        return None;
    }
    let meta_path = locale_dir.join(CUSTOM_PROVIDER_METADATA_FILE);
    let text = std::fs::read_to_string(meta_path).ok()?;
    serde_json::from_str(&text).ok()
}

fn list_custom_hunspell_metadata(data_dir: &Path) -> Vec<CustomHunspellMetadata> {
    let root = hunspell_install_root(data_dir);
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let Some(locale) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Some(meta) = read_custom_hunspell_metadata(data_dir, &locale) {
            list.push(meta);
        }
    }
    list.sort_by(|left, right| left.locale.cmp(&right.locale));
    list
}

pub fn list_hunspell_catalog_in_dir(data_dir: Option<&Path>) -> Vec<HunspellCatalogEntry> {
    let mut entries = vec![HunspellCatalogEntry {
        schema_version: PROVIDER_CAPABILITY_SCHEMA_VERSION,
        id: "hunspell:en_US".to_string(),
        locale: "en_US".to_string(),
        display_name: "English (US)".to_string(),
        language_tag: "en-US".to_string(),
        scripts: vec!["Latn".to_string()],
        installed: true,
        bundled: true,
        source: "Bundled with Typsastra".to_string(),
        support_level: "enhanced".to_string(),
        stability: "stable".to_string(),
        boundary_mode: "unicode-word".to_string(),
        boundary_quality: "tested".to_string(),
        correction_quality: "dictionary".to_string(),
        supports_spellcheck: true,
        supports_corrections: true,
        supports_completion: true,
        supports_segmentation: false,
        supports_custom_dictionary: true,
        has_editing_policy: false,
        provider_type: "dictionary-only".to_string(),
        download_size: 0,
        license: "Public Domain / MIT / BSD".to_string(),
        version: "1.0.0".to_string(),
        checksum: "".to_string(),
    }];
    entries.extend(
        HUNSPELL_CATALOG
            .iter()
            .map(|spec| catalog_entry(data_dir, spec)),
    );
    if let Some(dir) = data_dir {
        for custom in list_custom_hunspell_metadata(dir) {
            let cap = custom_hunspell_provider_capabilities(&custom);
            entries.push(HunspellCatalogEntry {
                schema_version: PROVIDER_CAPABILITY_SCHEMA_VERSION,
                id: cap.id,
                locale: custom.locale,
                display_name: cap.display_name,
                language_tag: cap.language_tag,
                scripts: cap.scripts,
                installed: true,
                bundled: false,
                source: "Custom headless dictionary".to_string(),
                support_level: cap.support_level,
                stability: cap.stability,
                boundary_mode: cap.boundary_mode,
                boundary_quality: cap.boundary_quality,
                correction_quality: cap.correction_quality,
                supports_spellcheck: cap.supports_spellcheck,
                supports_corrections: cap.supports_corrections,
                supports_completion: cap.supports_completion,
                supports_segmentation: cap.supports_segmentation,
                supports_custom_dictionary: cap.supports_custom_dictionary,
                has_editing_policy: cap.has_editing_policy,
                provider_type: cap.provider_type,
                download_size: 0,
                license: cap.license,
                version: cap.version,
                checksum: "".to_string(),
            });
        }
    }
    entries
}

fn verify_sha256(content: &[u8], expected_hash: &str) -> Result<(), String> {
    let mut hasher = Sha256::new();
    hasher.update(content);
    let result = hasher.finalize();
    let actual_hash = format!("{:x}", result);
    if actual_hash == expected_hash {
        Ok(())
    } else {
        Err(format!(
            "Checksum verification failed. Expected: {}, got: {}",
            expected_hash, actual_hash
        ))
    }
}

fn hunspell_encoding(aff: &[u8]) -> &'static encoding_rs::Encoding {
    let header = String::from_utf8_lossy(aff);
    for line in header.lines() {
        let Some(value) = line.strip_prefix("SET ") else {
            continue;
        };
        let label = value.trim();
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            return encoding;
        }
        if label.eq_ignore_ascii_case("ISO8859-1") || label.eq_ignore_ascii_case("ISO-8859-1") {
            return encoding_rs::WINDOWS_1252;
        }
    }
    encoding_rs::UTF_8
}

fn decode_hunspell_bytes(
    bytes: &[u8],
    encoding: &'static encoding_rs::Encoding,
    name: &str,
) -> Result<String, String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.to_string());
    }
    let (text, _, had_errors) = encoding.decode(bytes);
    if had_errors {
        return Err(format!("{name} is not valid {} text.", encoding.name()));
    }
    Ok(text.into_owned())
}

fn decode_hunspell_dictionary(aff: &[u8], dic: &[u8]) -> Result<(String, String), String> {
    let encoding = hunspell_encoding(aff);
    Ok((
        decode_hunspell_bytes(aff, encoding, "The Hunspell .aff file")?,
        decode_hunspell_bytes(dic, encoding, "The Hunspell .dic file")?,
    ))
}

fn read_hunspell_dictionary(path: &Path) -> Result<(String, String), String> {
    let aff_path = path.join(format!(
        "{}.aff",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
    ));
    let dic_path = path.join(format!(
        "{}.dic",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
    ));
    let aff = std::fs::read(&aff_path)
        .map_err(|error| format!("Failed to read {}: {error}", aff_path.display()))?;
    let dic = std::fs::read(&dic_path)
        .map_err(|error| format!("Failed to read {}: {error}", dic_path.display()))?;
    decode_hunspell_dictionary(&aff, &dic)
}

fn is_safe_locale_identifier(locale: &str) -> bool {
    !locale.is_empty()
        && locale.len() <= 48
        && locale
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

pub async fn install_hunspell_dictionary_to_dir(
    registry: &SegmentationRegistry,
    data_dir: &Path,
    locale: &str,
) -> Result<Vec<ProviderCapabilities>, String> {
    let spec = find_hunspell_spec(locale)
        .ok_or_else(|| format!("{locale} is not in Typsastra's Hunspell catalog."))?;
    let aff_url = format!("{LIBREOFFICE_RAW_BASE}/{}", spec.aff_path);
    let dic_url = format!("{LIBREOFFICE_RAW_BASE}/{}", spec.dic_path);
    let (aff_bytes, dic_bytes) = tokio::try_join!(
        download_bytes(&aff_url, 8 * 1024 * 1024),
        download_bytes(&dic_url, 32 * 1024 * 1024)
    )?;

    verify_sha256(&aff_bytes, spec.aff_hash)
        .map_err(|e| format!("Verification failed for {}.aff: {}", spec.locale, e))?;
    verify_sha256(&dic_bytes, spec.dic_hash)
        .map_err(|e| format!("Verification failed for {}.dic: {}", spec.locale, e))?;

    let (aff, dic) = decode_hunspell_dictionary(&aff_bytes, &dic_bytes)?;
    GenericHunspellProvider::new(
        spec.locale,
        spec.display_name,
        spec.language_tag,
        spec.pattern,
        &aff,
        &dic,
        spec.version,
        spec.license,
    )?;

    let locale_dir = hunspell_install_root(data_dir).join(spec.locale);
    std::fs::create_dir_all(&locale_dir)
        .map_err(|error| format!("Failed to create {}: {error}", locale_dir.display()))?;

    let aff_path = locale_dir.join(format!("{}.aff", spec.locale));
    let mut temp_aff = tempfile::NamedTempFile::new_in(&locale_dir)
        .map_err(|error| format!("Failed to create temp aff file: {error}"))?;
    temp_aff
        .write_all(&aff_bytes)
        .map_err(|error| format!("Failed to write to temp aff file: {error}"))?;
    temp_aff
        .persist(&aff_path)
        .map_err(|error| format!("Failed to persist atomic aff file: {error}"))?;

    let dic_path = locale_dir.join(format!("{}.dic", spec.locale));
    let mut temp_dic = tempfile::NamedTempFile::new_in(&locale_dir)
        .map_err(|error| format!("Failed to create temp dic file: {error}"))?;
    temp_dic
        .write_all(&dic_bytes)
        .map_err(|error| format!("Failed to write to temp dic file: {error}"))?;
    temp_dic
        .persist(&dic_path)
        .map_err(|error| format!("Failed to persist atomic dic file: {error}"))?;

    let metadata_path = locale_dir.join("metadata.json");
    let metadata = serde_json::json!({
        "locale": spec.locale,
        "displayName": spec.display_name,
        "languageTag": spec.language_tag,
        "version": spec.version,
        "license": spec.license,
        "providerType": "dictionary-only",
        "downloadSize": spec.aff_size + spec.dic_size,
        "checksum": spec.dic_hash,
    });
    let metadata_str = serde_json::to_string_pretty(&metadata)
        .map_err(|error| format!("Failed to serialize metadata: {error}"))?;

    let mut temp_meta = tempfile::NamedTempFile::new_in(&locale_dir)
        .map_err(|error| format!("Failed to create temp metadata file: {error}"))?;
    temp_meta
        .write_all(metadata_str.as_bytes())
        .map_err(|error| format!("Failed to write temp metadata file: {error}"))?;
    temp_meta
        .persist(&metadata_path)
        .map_err(|error| format!("Failed to persist metadata.json: {error}"))?;

    registry.reload_installed(data_dir)?;
    registry.provider_capabilities()
}

pub fn install_custom_hunspell_dictionary_to_dir(
    registry: &SegmentationRegistry,
    data_dir: &Path,
    request: &CustomHunspellInstallRequest,
) -> Result<Vec<ProviderCapabilities>, String> {
    let locale = request.locale.trim();
    if !is_safe_locale_identifier(locale) {
        return Err(format!(
            "Invalid custom dictionary locale '{locale}': use ASCII letters, digits, '_', or '-'."
        ));
    }
    if locale.eq_ignore_ascii_case("en_US") || find_hunspell_spec(locale).is_some() {
        return Err(format!(
            "Locale '{locale}' collides with a built-in/catalog Hunspell locale; choose a distinct custom locale name."
        ));
    }
    let aff_bytes = std::fs::read(&request.aff_path).map_err(|error| {
        format!(
            "Failed to read custom .aff file '{}': {error}",
            request.aff_path.display()
        )
    })?;
    let dic_bytes = std::fs::read(&request.dic_path).map_err(|error| {
        format!(
            "Failed to read custom .dic file '{}': {error}",
            request.dic_path.display()
        )
    })?;
    let language_tag = request
        .language_tag
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| locale.replace('_', "-"));
    let display_name = request
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(locale)
        .to_string();
    let pattern = request
        .pattern
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_pattern_for_language_tag(&language_tag).to_string());
    let version = request
        .version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("custom-1.0")
        .to_string();
    let license = request
        .license
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("LicenseRef-User-Provided")
        .to_string();
    validate_license(&format!("hunspell:{locale}"), &license)?;

    let (aff, dic) = decode_hunspell_dictionary(&aff_bytes, &dic_bytes)?;
    GenericHunspellProvider::new(
        locale,
        &display_name,
        &language_tag,
        &pattern,
        &aff,
        &dic,
        &version,
        &license,
    )?;

    let locale_dir = hunspell_install_root(data_dir).join(locale);
    std::fs::create_dir_all(&locale_dir)
        .map_err(|error| format!("Failed to create {}: {error}", locale_dir.display()))?;

    let aff_dest = locale_dir.join(format!("{locale}.aff"));
    let mut temp_aff = tempfile::NamedTempFile::new_in(&locale_dir)
        .map_err(|error| format!("Failed to create temp aff file: {error}"))?;
    temp_aff
        .write_all(&aff_bytes)
        .map_err(|error| format!("Failed to write temp aff file: {error}"))?;
    temp_aff
        .persist(&aff_dest)
        .map_err(|error| format!("Failed to persist aff file: {error}"))?;

    let dic_dest = locale_dir.join(format!("{locale}.dic"));
    let mut temp_dic = tempfile::NamedTempFile::new_in(&locale_dir)
        .map_err(|error| format!("Failed to create temp dic file: {error}"))?;
    temp_dic
        .write_all(&dic_bytes)
        .map_err(|error| format!("Failed to write temp dic file: {error}"))?;
    temp_dic
        .persist(&dic_dest)
        .map_err(|error| format!("Failed to persist dic file: {error}"))?;

    let custom_meta = CustomHunspellMetadata {
        locale: locale.to_string(),
        display_name,
        language_tag,
        pattern,
        version,
        license,
    };
    let meta_json = serde_json::to_string_pretty(&custom_meta)
        .map_err(|error| format!("Failed to serialize custom metadata: {error}"))?;
    let meta_dest = locale_dir.join(CUSTOM_PROVIDER_METADATA_FILE);
    let mut temp_meta = tempfile::NamedTempFile::new_in(&locale_dir)
        .map_err(|error| format!("Failed to create temp metadata file: {error}"))?;
    temp_meta
        .write_all(meta_json.as_bytes())
        .map_err(|error| format!("Failed to write temp metadata file: {error}"))?;
    temp_meta
        .persist(&meta_dest)
        .map_err(|error| format!("Failed to persist custom_provider.json: {error}"))?;

    // Force-evict any prior cached instance of this custom locale before reloading.
    registry
        .providers
        .write()
        .map_err(|_| "Language provider registry lock is poisoned.".to_string())?
        .retain(|provider| provider.id() != format!("hunspell:{locale}"));
    registry.reload_installed(data_dir)?;
    registry.provider_capabilities()
}

pub fn remove_hunspell_dictionary_from_dir(
    registry: &SegmentationRegistry,
    data_dir: &Path,
    locale: &str,
) -> Result<Vec<ProviderCapabilities>, String> {
    if !is_safe_locale_identifier(locale) {
        return Err(format!("Invalid dictionary locale '{locale}'."));
    }
    if locale.eq_ignore_ascii_case("en_US") {
        return Err("Bundled dictionary 'en_US' cannot be removed.".to_string());
    }
    let locale_dir = hunspell_install_root(data_dir).join(locale);
    if locale_dir.exists() {
        std::fs::remove_dir_all(&locale_dir).map_err(|error| {
            format!(
                "Failed to remove dictionary files at {}: {error}",
                locale_dir.display()
            )
        })?;
    }
    registry.reload_installed(data_dir)?;
    registry.provider_capabilities()
}

fn complete_with_provider(
    provider: &dyn LanguageSegmenter,
    request: &CompletionRequest,
) -> Result<Option<CompletionResponse>, String> {
    if !provider.supports_completion() {
        return Ok(None);
    }
    let analysis = provider.analyze(&request.text)?;
    let Some(end_index) = analysis
        .tokens
        .iter()
        .rposition(|token| token.from < request.cursor_utf16 && token.to == request.cursor_utf16)
    else {
        return Ok(None);
    };
    // Khmer compounds can be segmented into an already-known word plus the
    // newly typed suffix. Try the longest recent token sequence first so a
    // prefix such as `សាលា` + `រ` remains `សាលារ`, not merely `រ`.
    let first_index = end_index.saturating_sub(3);
    let utf16_boundaries = utf16_to_byte_boundaries(&request.text);
    let user_terms = request
        .user_dictionary
        .iter()
        .map(|word| word.trim())
        .filter(|word| !word.is_empty())
        .map(|word| (word.replace('’', "'").to_lowercase(), word))
        .collect::<Vec<_>>();
    for start_index in first_index..=end_index {
        let prefix = analysis.tokens[start_index..=end_index]
            .iter()
            .map(|token| token.text.as_str())
            .collect::<String>();
        let typed_prefix = utf16_byte_range(
            &utf16_boundaries,
            analysis.tokens[start_index].from,
            request.cursor_utf16,
            request.text.len(),
        )
        .map(|range| &request.text[range])
        .unwrap_or(prefix.as_str());
        let limit = request.limit.min(50);
        let mut options = user_terms
            .iter()
            .filter(|(normalized, word)| provider.supports(word) && normalized.starts_with(&prefix))
            .map(|(_, word)| (*word).to_string())
            .collect::<Vec<_>>();
        options.sort_by(|left, right| {
            left.encode_utf16()
                .count()
                .cmp(&right.encode_utf16().count())
                .then_with(|| left.cmp(right))
        });
        options.dedup();
        for option in provider.autocomplete(&prefix, limit) {
            let option = apply_completion_casing(typed_prefix, &option);
            if !options.iter().any(|candidate| candidate == &option) {
                options.push(option);
            }
        }
        let typed_is_known_variant = provider.is_known_word(&prefix)
            && user_terms
                .iter()
                .any(|(normalized, word)| normalized == &prefix && *word != typed_prefix);
        if typed_is_known_variant && !options.iter().any(|option| option == typed_prefix) {
            options.insert(0, typed_prefix.to_string());
        }
        let normalized_prefix = typed_prefix.replace('’', "'").to_lowercase();
        let preferred_prefix = user_terms
            .iter()
            .find(|(normalized, _)| *normalized == normalized_prefix)
            .map(|(_, word)| *word)
            .unwrap_or(typed_prefix);
        if provider.is_known_word(&prefix)
            && !options.iter().any(|option| option == preferred_prefix)
        {
            options.insert(0, preferred_prefix.to_string());
        }
        options.truncate(limit);
        if !options.is_empty() {
            return Ok(Some(CompletionResponse {
                provider: provider.id().to_owned(),
                from: analysis.tokens[start_index].from,
                to: request.cursor_utf16,
                options,
            }));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::AnalyzeChunk;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct KhmerReferenceFixture {
        fixture_version: u32,
        upstream_commit: String,
        segmentation: Vec<KhmerSegmentationFixture>,
        normalization: Vec<KhmerNormalizationFixture>,
        completion: Vec<KhmerCompletionFixture>,
    }

    #[derive(serde::Deserialize)]
    struct KhmerSegmentationFixture {
        name: String,
        input: String,
        tokens: Vec<KhmerTokenFixture>,
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct KhmerTokenFixture {
        normalized: String,
        source: String,
        from: usize,
        to: usize,
        known: bool,
        #[serde(default)]
        known_prefix: Option<bool>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct KhmerNormalizationFixture {
        name: String,
        input: String,
        normalized: String,
        source: String,
        byte_from: usize,
        byte_to: usize,
        from: usize,
        to: usize,
        normalized_changed: bool,
    }

    #[derive(serde::Deserialize)]
    struct KhmerCompletionFixture {
        name: String,
        input: String,
        cursor: usize,
        from: usize,
        to: usize,
        first: String,
    }

    fn source_slice_utf16(text: &str, from: usize, to: usize) -> String {
        let map = utf16_to_byte_boundaries(text);
        let range = utf16_byte_range(&map, from, to, text.len()).expect("valid fixture range");
        text[range].to_string()
    }

    #[test]
    fn decodes_hunspell_dictionaries_declared_as_iso8859_1() {
        let aff = b"SET ISO8859-1\nTRY \xE4\xF6\xFC\n";
        let dic = b"2\nWetter\nM\xE4dchen\n";
        let (aff_text, dic_text) =
            decode_hunspell_dictionary(aff, dic).expect("decode German dictionary bytes");
        assert!(aff_text.contains("TRY äöü"));
        assert!(dic_text.contains("Mädchen"));

        let provider = GenericHunspellProvider::new(
            "de_DE",
            "German (Germany)",
            "de-DE",
            "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
            &aff_text,
            &dic_text,
            "test",
            "test",
        )
        .expect("load decoded dictionary");
        assert!(provider.is_known_word("Mädchen"));
        assert!(!provider.is_known_word("Mädchn"));
    }

    #[test]
    fn khmer_user_dictionary_word_replaces_overlapping_segments() {
        let word = "សេចក្តី";
        let mut tokens = vec![
            SegmentToken {
                text: "សេច".to_string(),
                from: 0,
                to: "សេច".encode_utf16().count(),
                known: false,
                known_prefix: false,
            },
            SegmentToken {
                text: "ក្តី".to_string(),
                from: "សេច".encode_utf16().count(),
                to: word.encode_utf16().count(),
                known: false,
                known_prefix: false,
            },
        ];

        apply_khmer_user_dictionary(word, &[word.to_string()], &mut tokens);

        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].text, word);
        assert_eq!(
            (tokens[0].from, tokens[0].to),
            (0, word.encode_utf16().count())
        );
        assert!(tokens[0].known);
    }

    fn lao_test_provider() -> GenericHunspellProvider {
        GenericHunspellProvider::new(
            "lo_LA",
            "Lao",
            "lo-LA",
            "[\\u0E80-\\u0EFF]+",
            "SET UTF-8\n",
            "6\nພາສາ\nລາວ\nປະເທດ\nສະບາຍດີ\nການສຶກສາ\nພາສາລາວ\n",
            "test-1",
            "GPL-3.0",
        )
        .expect("Lao test provider")
    }

    fn german_test_provider() -> GenericHunspellProvider {
        GenericHunspellProvider::new(
            "de_DE",
            "German (Germany)",
            "de-DE",
            "[\\p{Script=Latin}][\\p{Script=Latin}\\p{M}'’\\-]*",
            "SET UTF-8\nTRY äöüÄÖÜß\n",
            "4\nheute\nHaus\nWetter\nMädchen\n",
            "test-1",
            "GPL-3.0",
        )
        .expect("German test provider")
    }

    fn serbian_test_provider() -> GenericHunspellProvider {
        GenericHunspellProvider::new(
            "sr",
            "Serbian (Cyrillic)",
            "sr-Cyrl",
            "[\\p{Script=Cyrillic}][\\p{Script=Cyrillic}\\p{M}'’\\-]*",
            "SET UTF-8\n",
            "2\nкућа\nБеоград\n",
            "test-1",
            "test",
        )
        .expect("Serbian test provider")
    }

    #[test]
    fn lao_icu4x_tokenizer_preserves_utf16_ranges() {
        let provider = lao_test_provider();
        assert_eq!(provider.provider_type(), "dictionary-plus-tokenizer");
        assert_eq!(provider.boundary_mode(), "icu4x-dictionary");
        assert!(provider.supports_segmentation());
        assert!(provider.supports_completion());
        let source = "😀ພາສາລາວ";
        let analysis = provider.analyze(source).expect("Lao analysis");
        let ranges: Vec<_> = analysis
            .tokens
            .iter()
            .map(|token| (token.text.as_str(), token.from, token.to, token.known))
            .collect();
        assert_eq!(ranges, vec![("ພາສາ", 2, 6, true), ("ລາວ", 6, 9, true)]);
    }

    #[test]
    fn lao_catalog_publishes_licensed_experimental_tokenizer_support() {
        let spec = find_hunspell_spec("lo_LA").expect("Lao catalog entry");
        let entry = catalog_entry(None, spec);
        assert_eq!(entry.provider_type, "dictionary-plus-tokenizer");
        assert_eq!(entry.support_level, "enhanced");
        assert_eq!(entry.stability, "experimental");
        assert_eq!(entry.boundary_mode, "icu4x-dictionary");
        assert_eq!(entry.license, "GPL-3.0");
        assert!(!entry.installed);
        assert!(!entry.bundled);
    }

    #[test]
    fn lao_completion_uses_the_segmented_active_word() {
        let provider = lao_test_provider();
        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: provider.id().to_string(),
                text: "😀ພາ".to_string(),
                cursor_utf16: 4,
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .expect("Lao completion")
        .expect("completion response");
        assert_eq!((response.from, response.to), (2, 4));
        assert!(response.options.iter().any(|word| word == "ພາສາ"));
    }

    #[test]
    fn latin_completion_preserves_typed_and_dictionary_case() {
        let provider = german_test_provider();
        let complete = |text: &str| {
            complete_with_provider(
                &provider,
                &CompletionRequest {
                    provider: provider.id().to_string(),
                    text: text.to_string(),
                    cursor_utf16: text.encode_utf16().count(),
                    limit: 10,
                    user_dictionary: Vec::new(),
                },
            )
            .expect("German completion")
            .expect("completion response")
            .options
        };

        assert!(
            complete("Heut").iter().any(|word| word == "Heute"),
            "sentence-start capitalization should be restored"
        );
        assert!(
            complete("hau").iter().any(|word| word == "Haus"),
            "dictionary noun capitalization should be preserved"
        );
        assert!(
            complete("HAU").iter().any(|word| word == "HAUS"),
            "all-caps typing should produce an all-caps completion"
        );
    }

    #[test]
    fn cyrillic_completion_restores_typed_and_dictionary_case() {
        let provider = serbian_test_provider();
        assert!(provider.supports_completion());
        let complete = |text: &str| {
            complete_with_provider(
                &provider,
                &CompletionRequest {
                    provider: provider.id().to_string(),
                    text: text.to_string(),
                    cursor_utf16: text.encode_utf16().count(),
                    limit: 10,
                    user_dictionary: Vec::new(),
                },
            )
            .expect("Serbian completion")
            .expect("completion response")
            .options
        };

        assert!(
            complete("Ку").iter().any(|word| word == "Кућа"),
            "sentence-start capitalization should be restored"
        );
        assert!(
            complete("бе").iter().any(|word| word == "Београд"),
            "dictionary proper-name capitalization should be preserved"
        );
    }

    #[test]
    fn completion_casing_keeps_mixed_case_words() {
        assert_eq!(apply_completion_casing("Heut", "heute"), "Heute");
        assert_eq!(apply_completion_casing("HAU", "Haus"), "HAUS");
        assert_eq!(apply_completion_casing("hau", "Haus"), "Haus");
        assert_eq!(apply_completion_casing("ReC", "receive"), "Receive");
        assert_eq!(apply_completion_casing("rEC", "receive"), "receive");
        assert_eq!(apply_completion_casing("REc", "receive"), "RECEIVE");
        assert_eq!(apply_completion_casing("Mc", "McDonald"), "McDonald");
        assert_eq!(apply_completion_casing("Iph", "iPhone"), "iPhone");
    }

    #[test]
    fn lao_provider_registration_does_not_change_khmer_results() {
        let khmer = Arc::new(KhmerProvider::new().expect("Khmer provider"));
        let lao = Arc::new(lao_test_provider());
        let source = "សាលារៀន ພາສາລາວ";
        let khmer_only = SegmentationRegistry {
            providers: Arc::new(RwLock::new(vec![khmer.clone()])),
            data_dir: Arc::new(RwLock::new(None)),
        }
        .analyze_ranges(AnalyzeRequest {
            chunks: vec![AnalyzeChunk {
                text: source.to_string(),
                start_utf16: 0,
                provider: None,
                content_mode: AnalyzeContentMode::TypstSource,
            }],
            user_dictionary: Vec::new(),
        })
        .expect("Khmer-only analysis");
        let mixed = SegmentationRegistry {
            providers: Arc::new(RwLock::new(vec![khmer, lao])),
            data_dir: Arc::new(RwLock::new(None)),
        }
        .analyze_ranges(AnalyzeRequest {
            chunks: vec![AnalyzeChunk {
                text: source.to_string(),
                start_utf16: 0,
                provider: None,
                content_mode: AnalyzeContentMode::TypstSource,
            }],
            user_dictionary: Vec::new(),
        })
        .expect("mixed analysis");
        let khmer_tokens = |response: &AnalyzeResponse| {
            response
                .tokens
                .iter()
                .filter(|token| token.provider == "khmer-segmenter")
                .map(|token| {
                    (
                        token.source_from_utf16,
                        token.source_to_utf16,
                        token.normalized_text.clone(),
                        token.known,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(khmer_tokens(&khmer_only), khmer_tokens(&mixed));
        assert!(mixed
            .tokens
            .iter()
            .any(|token| token.provider == "hunspell:lo_LA"));
        assert_eq!(source, "សាលារៀន ພາສາລາວ");
    }

    #[test]
    fn khmer_reference_provider_fixtures_are_locked() {
        const PINNED_UPSTREAM: &str = "d21973f2860663c9e1f183094e56cb79c39da8fd";
        let fixture: KhmerReferenceFixture =
            serde_json::from_str(include_str!("../../../tests/fixtures/khmer/provider.json"))
                .expect("Khmer provider reference fixture");
        assert_eq!(fixture.fixture_version, 1);
        assert_eq!(fixture.upstream_commit, PINNED_UPSTREAM);

        let provider = KhmerProvider::new().expect("Khmer provider");
        for example in fixture.segmentation {
            let analysis = provider
                .analyze(&example.input)
                .unwrap_or_else(|error| panic!("{}: {error}", example.name));
            let actual: Vec<KhmerTokenFixture> = analysis
                .tokens
                .iter()
                .filter(|token| {
                    token
                        .text
                        .chars()
                        .any(|character| ('\u{1780}'..='\u{17d3}').contains(&character))
                })
                .map(|token| KhmerTokenFixture {
                    normalized: token.text.clone(),
                    source: source_slice_utf16(&example.input, token.from, token.to),
                    from: token.from,
                    to: token.to,
                    known: token.known,
                    known_prefix: example
                        .tokens
                        .iter()
                        .find(|expected| expected.from == token.from && expected.to == token.to)
                        .and_then(|expected| expected.known_prefix)
                        .map(|_| token.known_prefix),
                })
                .collect();
            assert_eq!(actual, example.tokens, "{}", example.name);
        }

        for example in fixture.normalization {
            let upstream = provider
                .segmenter
                .segment_detailed(&example.input)
                .unwrap_or_else(|error| panic!("{} upstream: {error}", example.name));
            let mapped = upstream
                .mapped_segments()
                .iter()
                .find(|segment| {
                    &upstream.normalized()[segment.normalized_range.clone()]
                        == example.normalized.as_str()
                })
                .unwrap_or_else(|| panic!("{}: upstream mapped segment not found", example.name));
            assert_eq!(
                mapped.source_range.start, example.byte_from,
                "{}",
                example.name
            );
            assert_eq!(mapped.source_range.end, example.byte_to, "{}", example.name);

            let analysis = provider
                .analyze(&example.input)
                .unwrap_or_else(|error| panic!("{}: {error}", example.name));
            assert_eq!(
                analysis.normalized_changed, example.normalized_changed,
                "{}",
                example.name
            );
            let token = analysis
                .tokens
                .iter()
                .find(|token| token.from == example.from && token.to == example.to)
                .unwrap_or_else(|| panic!("{}: mapped token not found", example.name));
            assert_eq!(token.text, example.normalized, "{}", example.name);
            assert_eq!(
                source_slice_utf16(&example.input, token.from, token.to),
                example.source,
                "{}",
                example.name
            );
        }

        for example in fixture.completion {
            let response = complete_with_provider(
                &provider,
                &CompletionRequest {
                    provider: provider.id().to_string(),
                    text: example.input,
                    cursor_utf16: example.cursor,
                    limit: 10,
                    user_dictionary: Vec::new(),
                },
            )
            .unwrap_or_else(|error| panic!("{}: {error}", example.name))
            .unwrap_or_else(|| panic!("{}: completion missing", example.name));
            assert_eq!(response.from, example.from, "{}", example.name);
            assert_eq!(response.to, example.to, "{}", example.name);
            assert_eq!(
                response.options.first().map(String::as_str),
                Some(example.first.as_str()),
                "{}",
                example.name
            );
        }
    }

    #[test]
    fn khmer_spellcheck_uses_upstream_diagnostics_and_corrections() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        let typed = "រយះពេល";
        let intended = "រយៈពេល";

        let analysis = provider.analyze(typed).expect("Khmer analysis");
        let diagnostic = analysis
            .tokens
            .iter()
            .find(|token| !token.known)
            .expect("upstream spelling diagnostic");
        assert_eq!(diagnostic.text, typed);
        assert_eq!(diagnostic.from, 0);
        assert_eq!(diagnostic.to, typed.encode_utf16().count());
        assert_eq!(
            provider.suggestions(typed, 5).first().map(String::as_str),
            Some(intended)
        );
    }

    #[test]
    fn refreshes_and_ranks_school_completion_for_each_prefix() {
        let provider = KhmerProvider::new().unwrap();
        for prefix in ["ស", "សា", "សាល", "សាលា", "សាលារ"] {
            let response = complete_with_provider(
                &provider,
                &CompletionRequest {
                    provider: "khmer-segmenter".to_string(),
                    text: prefix.into(),
                    cursor_utf16: prefix.encode_utf16().count(),
                    limit: 10,
                    user_dictionary: Vec::new(),
                },
            )
            .unwrap()
            .expect("completion response");
            if provider.is_known_word(prefix) {
                assert_eq!(response.options.first().map(String::as_str), Some(prefix));
            } else {
                assert!(!response.options.iter().any(|option| option == prefix));
            }
        }
        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "khmer-segmenter".to_string(),
                text: "សាលា".into(),
                cursor_utf16: "សាលា".encode_utf16().count(),
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .unwrap()
        .expect("school completion");
        assert_eq!(response.options.first().map(String::as_str), Some("សាលា"));
        assert!(response.options.iter().any(|option| option == "សាលារៀន"));
        let continued = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "khmer-segmenter".to_string(),
                text: "សាលារ".into(),
                cursor_utf16: "សាលារ".encode_utf16().count(),
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .unwrap()
        .expect("continued school completion");
        assert_eq!(continued.from, 0);
        assert_eq!(
            continued.options.first().map(String::as_str),
            Some("សាលារៀន")
        );
    }

    #[test]
    fn includes_the_current_known_word_as_a_completion_option() {
        let provider = KhmerProvider::new().unwrap();
        let word = "ការងារ";
        assert!(provider.is_known_word(word));
        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "khmer-segmenter".to_string(),
                text: word.into(),
                cursor_utf16: word.encode_utf16().count(),
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .unwrap()
        .expect("known word completion");
        assert_eq!(response.from, 0);
        assert_eq!(response.to, word.encode_utf16().count());
        assert_eq!(response.options.first().map(String::as_str), Some(word));
    }

    #[test]
    fn accepts_visual_coeng_da_and_ta_spelling_variants() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        let coeng_da = "ស្ដាប់";
        let coeng_ta = "ស្តាប់";

        assert!(provider.is_known_word(coeng_da));
        assert!(provider.is_known_word(coeng_ta));

        for word in [coeng_da, coeng_ta] {
            let analysis = provider.analyze(word).expect("visual spelling analysis");
            assert!(analysis.tokens.iter().all(|token| token.known), "{word}");
        }
    }

    #[test]
    fn completes_a_visual_coeng_ta_prefix_with_the_curated_spelling() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "khmer-segmenter".to_string(),
                text: "ស្តាប".to_string(),
                cursor_utf16: "ស្តាប".encode_utf16().count(),
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .expect("visual prefix completion")
        .expect("completion response");

        assert_eq!(response.from, 0);
        assert_eq!(response.to, "ស្តាប".encode_utf16().count());
        assert!(response.options.iter().any(|word| word == "ស្ដាប់"));
    }

    #[test]
    fn accepts_practical_community_spelling_variants() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        // The official RAC spelling and the reviewed practical community
        // variants must all be treated as known under community authority.
        for word in ["ឱ្យ", "អោយ", "ឲ្យ"] {
            assert!(provider.is_known_word(word), "{word} should be known");
            let analysis = provider.analyze(word).expect("practical spelling analysis");
            assert!(
                analysis.tokens.iter().all(|token| token.known),
                "{word} should analyze as known"
            );
        }
    }

    #[test]
    fn completes_a_practical_community_prefix() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "khmer-segmenter".to_string(),
                text: "អោ".to_string(),
                cursor_utf16: "អោ".encode_utf16().count(),
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .expect("practical prefix completion")
        .expect("completion response");

        assert_eq!(response.from, 0);
        assert_eq!(response.to, "អោ".encode_utf16().count());
        assert!(
            response.options.iter().any(|word| word == "អោយ"),
            "community spelling should be offered: {:?}",
            response.options
        );
    }

    #[test]
    fn includes_a_khmer_user_dictionary_word_in_completion() {
        let provider = KhmerProvider::new().unwrap();
        let word = "កខគ";
        assert!(!provider.is_known_word(word));
        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "khmer-segmenter".to_string(),
                text: "កខ".into(),
                cursor_utf16: "កខ".encode_utf16().count(),
                limit: 10,
                user_dictionary: vec![word.to_string()],
            },
        )
        .unwrap()
        .expect("personal Khmer completion");
        assert_eq!(response.from, 0);
        assert_eq!(response.options.first().map(String::as_str), Some(word));
    }

    #[test]
    fn analyzes_khmer_with_editor_safe_ranges() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        let analysis = provider.analyze("ក្រុមហ៊ុនទទួលបានប្រាក់ចំណូល").expect("analysis");
        assert!(!analysis.normalized_changed);
        assert!(!analysis.tokens.is_empty());
        assert!(analysis.tokens.iter().all(|token| token.from <= token.to));
    }

    #[test]
    fn preserves_source_ranges_through_normalization_and_utf16_conversion() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        let source = "\u{1f600}\u{1780}\u{17c6}\u{17b6}";
        let analysis = provider.analyze(source).expect("analysis");
        assert!(analysis.normalized_changed);
        let khmer_tokens: Vec<_> = analysis
            .tokens
            .iter()
            .filter(|token| {
                token
                    .text
                    .chars()
                    .any(|character| ('\u{1780}'..='\u{17ff}').contains(&character))
            })
            .collect();
        assert!(!khmer_tokens.is_empty());
        assert_eq!(khmer_tokens.first().unwrap().from, 2);
        assert_eq!(khmer_tokens.last().unwrap().to, 5);

        let composed = provider
            .analyze("\u{1f600}\u{1780}\u{17c1}\u{17b8}")
            .expect("composed vowel analysis");
        assert!(composed.normalized_changed);
        assert!(composed
            .tokens
            .iter()
            .any(|token| token.from == 2 && token.to == 5));
    }

    #[test]
    fn preserves_ranges_across_removed_joiners() {
        let provider = KhmerProvider::new().expect("Khmer provider");
        for joiner in ['\u{200b}', '\u{200c}', '\u{200d}'] {
            let source = format!("\u{1f600}\u{1780}{joiner}\u{17b6}");
            let analysis = provider.analyze(&source).expect("joiner analysis");
            assert!(analysis
                .tokens
                .iter()
                .any(|token| token.from == 2 && token.to == 5));
        }
    }

    struct MockProvider;
    impl LanguageSegmenter for MockProvider {
        fn id(&self) -> &'static str {
            "mock-provider"
        }
        fn pattern(&self) -> &'static str {
            "[a-zA-Z]+"
        }
        fn supports(&self, text: &str) -> bool {
            text.chars().any(|c| c.is_ascii_alphabetic())
        }
        fn analyze(&self, text: &str) -> Result<TextAnalysis, String> {
            let mut tokens = Vec::new();
            let mut start = None;
            let mut current_utf16 = 0;
            for (index, character) in text.char_indices() {
                let is_alpha = character.is_ascii_alphabetic();
                match (start, is_alpha) {
                    (None, true) => start = Some((index, current_utf16)),
                    (Some((_from_byte, from_utf16)), false) => {
                        let word = &text[_from_byte..index];
                        tokens.push(SegmentToken {
                            text: word.to_string(),
                            from: from_utf16,
                            to: current_utf16,
                            known: word == "hello" || word == "world",
                            known_prefix: false,
                        });
                        start = None;
                    }
                    _ => {}
                }
                current_utf16 += character.len_utf16();
            }
            if let Some((_from_byte, from_utf16)) = start {
                let word = &text[_from_byte..];
                tokens.push(SegmentToken {
                    text: word.to_string(),
                    from: from_utf16,
                    to: current_utf16,
                    known: word == "hello" || word == "world",
                    known_prefix: false,
                });
            }
            Ok(TextAnalysis {
                provider: self.id(),
                normalized_changed: false,
                tokens,
            })
        }
        fn suggestions(&self, _word: &str, _limit: usize) -> Vec<String> {
            vec!["hello".to_string(), "world".to_string()]
        }
    }

    struct GreekMockProvider;
    impl LanguageSegmenter for GreekMockProvider {
        fn id(&self) -> &'static str {
            "mock-greek"
        }
        fn display_name(&self) -> &'static str {
            "Mock Greek"
        }
        fn language_tag(&self) -> &'static str {
            "el"
        }
        fn scripts(&self) -> &[&str] {
            &["Grek"]
        }
        fn support_level(&self) -> &'static str {
            "enhanced"
        }
        fn boundary_quality(&self) -> &'static str {
            "tested"
        }
        fn pattern(&self) -> &'static str {
            "[\u{0370}-\u{03ff}]+"
        }
        fn supports(&self, text: &str) -> bool {
            text.chars()
                .any(|character| ('\u{0370}'..='\u{03ff}').contains(&character))
        }
        fn analyze(&self, text: &str) -> Result<TextAnalysis, String> {
            let mut tokens = Vec::new();
            let mut start = None::<usize>;
            let mut utf16 = 0;
            for character in text.chars() {
                let is_greek = ('\u{0370}'..='\u{03ff}').contains(&character);
                match (start, is_greek) {
                    (None, true) => start = Some(utf16),
                    (Some(from), false) => {
                        tokens.push(SegmentToken {
                            text: "mock-greek-word".to_string(),
                            from,
                            to: utf16,
                            known: false,
                            known_prefix: false,
                        });
                        start = None;
                    }
                    _ => {}
                }
                utf16 += character.len_utf16();
            }
            if let Some(from) = start {
                tokens.push(SegmentToken {
                    text: "mock-greek-word".to_string(),
                    from,
                    to: utf16,
                    known: false,
                    known_prefix: false,
                });
            }
            Ok(TextAnalysis {
                provider: self.id(),
                normalized_changed: false,
                tokens,
            })
        }
        fn suggestions(&self, _word: &str, _limit: usize) -> Vec<String> {
            Vec::new()
        }
    }

    struct FailingProvider;
    impl LanguageSegmenter for FailingProvider {
        fn id(&self) -> &'static str {
            "mock-failing"
        }
        fn pattern(&self) -> &'static str {
            "[A-Za-z]+"
        }
        fn supports(&self, text: &str) -> bool {
            text.chars()
                .any(|character| character.is_ascii_alphabetic())
        }
        fn analyze(&self, _text: &str) -> Result<TextAnalysis, String> {
            Err("intentional provider failure".to_string())
        }
        fn suggestions(&self, _word: &str, _limit: usize) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn merges_tokens_from_multiple_providers() {
        use crate::provider::AnalyzeRequest;

        let registry = SegmentationRegistry {
            providers: Arc::new(RwLock::new(vec![
                Arc::new(KhmerProvider::new().unwrap()),
                Arc::new(MockProvider),
            ])),
            data_dir: Arc::new(RwLock::new(None)),
        };

        let response = registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![
                    crate::provider::AnalyzeChunk {
                        text: "សាលារៀន hello invalidword".to_string(),
                        start_utf16: 0,
                        provider: Some("mock-provider".to_string()),
                        content_mode: AnalyzeContentMode::TypstSource,
                    },
                    crate::provider::AnalyzeChunk {
                        text: "សាលារៀន hello invalidword".to_string(),
                        start_utf16: 0,
                        provider: Some("khmer-segmenter".to_string()),
                        content_mode: AnalyzeContentMode::TypstSource,
                    },
                ],
                user_dictionary: Vec::new(),
            })
            .expect("analyze language ranges");

        assert!(!response.tokens.is_empty());
        let khmer_tokens: Vec<_> = response
            .tokens
            .iter()
            .filter(|t| t.provider == "khmer-segmenter")
            .collect();
        let mock_tokens: Vec<_> = response
            .tokens
            .iter()
            .filter(|t| t.provider == "mock-provider")
            .collect();

        assert!(!khmer_tokens.is_empty());
        assert!(!mock_tokens.is_empty());

        assert!(khmer_tokens
            .iter()
            .any(|t| t.source_text == "សាលារៀន" && t.known));
        assert!(mock_tokens
            .iter()
            .any(|t| t.source_text == "hello" && t.known));
        assert!(mock_tokens
            .iter()
            .any(|t| t.source_text == "invalidword" && !t.known));
    }

    #[test]
    fn merges_mixed_scripts_with_exact_utf16_ranges_and_isolates_failures() {
        let registry = SegmentationRegistry {
            providers: Arc::new(RwLock::new(vec![
                Arc::new(KhmerProvider::new().unwrap()),
                Arc::new(EnglishHunspellProvider::new().unwrap()),
                Arc::new(GreekMockProvider),
                Arc::new(FailingProvider),
            ])),
            data_dir: Arc::new(RwLock::new(None)),
        };
        let text = "😀 សាលារៀន hello κόσμος";
        let response = registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![crate::provider::AnalyzeChunk {
                    text: text.to_string(),
                    start_utf16: 7,
                    provider: None,
                    content_mode: AnalyzeContentMode::TypstSource,
                }],
                user_dictionary: Vec::new(),
            })
            .expect("mixed analysis");

        for (provider, source) in [
            ("khmer-segmenter", "សាលារៀន"),
            ("hunspell:en_US", "hello"),
            ("mock-greek", "κόσμος"),
        ] {
            let token = response
                .tokens
                .iter()
                .find(|token| token.provider == provider && token.source_text == source)
                .unwrap_or_else(|| panic!("missing {provider} token for {source}"));
            let byte_from = text.find(source).expect("source range");
            let expected_from = 7 + text[..byte_from].encode_utf16().count();
            assert_eq!(token.source_from_utf16, expected_from);
            assert_eq!(
                token.source_to_utf16,
                expected_from + source.encode_utf16().count()
            );
        }
        assert!(response.failures.iter().any(|failure| {
            failure.provider == "mock-failing"
                && failure.message == "intentional provider failure"
                && failure.source_from_utf16 == 7
        }));
        assert!(response
            .tokens
            .iter()
            .any(|token| token.provider == "hunspell:en_US"));
    }

    #[test]
    fn english_hunspell_provider_checks_and_suggests_words() {
        let provider = EnglishHunspellProvider::new().expect("English provider");
        let analysis = provider
            .analyze("This sentence has a recieve typo.")
            .expect("analysis");
        assert!(analysis
            .tokens
            .iter()
            .any(|token| token.text == "sentence" && token.known));
        assert!(analysis
            .tokens
            .iter()
            .any(|token| token.text == "recieve" && !token.known));
        let suggestions = provider.suggestions("recieve", 8);
        assert!(suggestions.iter().any(|word| word == "receive"));
    }

    #[test]
    fn mixed_case_spellings_are_not_accepted_as_case_variants() {
        let provider = EnglishHunspellProvider::new().expect("English provider");
        let analysis = provider
            .analyze("latex Latex LATEX LaTeX")
            .expect("analysis");
        let known = analysis
            .tokens
            .iter()
            .map(|token| token.known)
            .collect::<Vec<_>>();
        assert_eq!(known, vec![true, true, true, false]);
    }

    #[test]
    fn english_hunspell_provider_completes_prefixes() {
        let provider = EnglishHunspellProvider::new().expect("English provider");
        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "hunspell:en_US".to_string(),
                text: "I went to schoo".to_string(),
                cursor_utf16: "I went to schoo".encode_utf16().count(),
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .expect("completion")
        .expect("completion response");
        assert_eq!(response.from, "I went to ".encode_utf16().count());
        assert_eq!(response.to, "I went to schoo".encode_utf16().count());
        assert!(response.options.iter().any(|word| word == "school"));
    }

    #[test]
    fn english_completion_restores_sentence_start_case() {
        let provider = EnglishHunspellProvider::new().expect("English provider");
        let complete = |text: &str| {
            complete_with_provider(
                &provider,
                &CompletionRequest {
                    provider: "hunspell:en_US".to_string(),
                    text: text.to_string(),
                    cursor_utf16: text.encode_utf16().count(),
                    limit: 10,
                    user_dictionary: Vec::new(),
                },
            )
            .expect("English completion")
            .expect("completion response")
            .options
        };

        assert!(
            complete("Tod").iter().any(|word| word == "Today"),
            "sentence-start capitalization should be restored"
        );
    }

    #[test]
    fn english_all_caps_words_are_checked_and_completed() {
        let provider = EnglishHunspellProvider::new().expect("English provider");
        let analysis = provider.analyze("THIS IS A RECIEVE").expect("analysis");
        let token = analysis
            .tokens
            .iter()
            .find(|token| token.text == "recieve")
            .expect("all-caps misspelling token");
        assert!(!token.known, "all-caps misspellings must stay checkable");

        let response = complete_with_provider(
            &provider,
            &CompletionRequest {
                provider: "hunspell:en_US".to_string(),
                text: "TOD".to_string(),
                cursor_utf16: 3,
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .expect("English completion")
        .expect("completion response");
        assert!(
            response.options.iter().any(|word| word == "TODAY"),
            "all-caps typing should produce an all-caps completion"
        );
    }

    #[test]
    fn english_completion_case_follows_the_first_two_letters() {
        let provider = EnglishHunspellProvider::new().expect("English provider");
        for (text, expected) in [
            ("REC", "RECEIVE"),
            ("Rec", "Receive"),
            ("rec", "receive"),
            ("ReC", "Receive"),
            ("rEC", "receive"),
            ("REc", "RECEIVE"),
        ] {
            let response = complete_with_provider(
                &provider,
                &CompletionRequest {
                    provider: "hunspell:en_US".to_string(),
                    text: text.to_string(),
                    cursor_utf16: text.encode_utf16().count(),
                    limit: 50,
                    user_dictionary: Vec::new(),
                },
            )
            .expect("English completion")
            .expect("completion response");
            assert!(
                response.options.iter().any(|word| word == expected),
                "prefix {text} should suggest {expected}, got {:?}",
                response.options
            );
        }
    }

    #[test]
    fn user_dictionary_terms_keep_their_exact_case() {
        let provider = EnglishHunspellProvider::new().expect("English provider");
        let user_dictionary = vec!["LaTeX".to_string()];
        for text in [
            "La", "la", "LA", "LAT", "lat", "LaT", "late", "latex", "Latex", "LATEX",
        ] {
            let response = complete_with_provider(
                &provider,
                &CompletionRequest {
                    provider: "hunspell:en_US".to_string(),
                    text: text.to_string(),
                    cursor_utf16: text.encode_utf16().count(),
                    limit: 50,
                    user_dictionary: user_dictionary.clone(),
                },
            )
            .expect("English completion")
            .expect("completion response");
            assert!(
                response.options.iter().any(|word| word == "LaTeX"),
                "prefix {text} should keep the user dictionary spelling, got {:?}",
                response.options
            );
            if text == "late" {
                assert!(
                    response.options.iter().any(|word| word == "latex"),
                    "dictionary and user dictionary spellings should both be offered"
                );
            }
            if matches!(text, "latex" | "Latex" | "LATEX") {
                assert!(
                    response.options.iter().any(|word| word == text),
                    "the typed dictionary spelling should remain visible, got {:?}",
                    response.options
                );
            }
        }
    }

    #[test]
    fn registry_bundles_english_by_default() {
        let registry = SegmentationRegistry::new().expect("registry");
        assert!(registry
            .loaded_provider_snapshot()
            .expect("loaded provider snapshot")
            .is_empty());
        assert!(registry
            .provider_capabilities()
            .expect("provider capabilities")
            .iter()
            .any(|provider| provider.id == "hunspell:en_US"));
        let response = registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![crate::provider::AnalyzeChunk {
                    text: "hello wrld".to_string(),
                    start_utf16: 0,
                    provider: None,
                    content_mode: AnalyzeContentMode::TypstSource,
                }],
                user_dictionary: Vec::new(),
            })
            .expect("analysis");
        assert!(response
            .tokens
            .iter()
            .any(|token| token.provider == "hunspell:en_US"
                && token.source_text == "wrld"
                && !token.known));
        assert_eq!(
            registry
                .loaded_provider_snapshot()
                .expect("loaded provider snapshot")
                .iter()
                .map(|provider| provider.id())
                .collect::<Vec<_>>(),
            vec!["hunspell:en_US"]
        );
    }

    #[test]
    fn installed_provider_remains_unloaded_until_routed() {
        let data_dir = tempfile::tempdir().expect("temporary data directory");
        let locale_dir = hunspell_install_root(data_dir.path()).join("en_GB");
        std::fs::create_dir_all(&locale_dir).expect("installed dictionary directory");
        std::fs::write(locale_dir.join("en_GB.aff"), EN_US_AFF).expect("installed affix file");
        std::fs::write(locale_dir.join("en_GB.dic"), EN_US_DIC).expect("installed dictionary file");

        let registry =
            SegmentationRegistry::new_with_data_dir(Some(data_dir.path())).expect("registry");
        let capabilities = registry
            .provider_capabilities()
            .expect("provider capabilities");
        let english_uk = capabilities
            .iter()
            .find(|provider| provider.id == "hunspell:en_GB")
            .expect("English UK capabilities");
        assert!(english_uk.supports_completion);
        assert_eq!(english_uk.support_level, "enhanced");
        assert!(registry
            .loaded_provider_snapshot()
            .expect("loaded provider snapshot")
            .is_empty());

        registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![crate::provider::AnalyzeChunk {
                    text: "hello wrld".to_string(),
                    start_utf16: 0,
                    provider: Some("hunspell:en_GB".to_string()),
                    content_mode: AnalyzeContentMode::PlainText,
                }],
                user_dictionary: Vec::new(),
            })
            .expect("routed analysis");

        assert_eq!(
            registry
                .loaded_provider_snapshot()
                .expect("loaded provider snapshot")
                .iter()
                .map(|provider| provider.id())
                .collect::<Vec<_>>(),
            vec!["hunspell:en_GB"]
        );

        let provider = registry
            .ensure_provider("hunspell:en_GB")
            .expect("load English UK provider")
            .expect("installed English UK provider");
        let completion = complete_with_provider(
            provider.as_ref(),
            &CompletionRequest {
                provider: "hunspell:en_GB".to_string(),
                text: "hel".to_string(),
                cursor_utf16: 3,
                limit: 10,
                user_dictionary: Vec::new(),
            },
        )
        .expect("English UK completion")
        .expect("completion response");
        assert!(
            completion
                .options
                .iter()
                .any(|word| word.to_lowercase().starts_with("hel")),
            "expected an English completion for `hel`, got {:?}",
            completion.options
        );
    }

    #[test]
    fn routed_plain_text_uses_only_the_requested_provider_and_fails_closed() {
        let registry = SegmentationRegistry::new().expect("registry");
        let response = registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![crate::provider::AnalyzeChunk {
                    text: "wrld".to_string(),
                    start_utf16: 9,
                    provider: Some("hunspell:en_US".to_string()),
                    content_mode: AnalyzeContentMode::PlainText,
                }],
                user_dictionary: Vec::new(),
            })
            .expect("routed analysis");
        assert!(response
            .tokens
            .iter()
            .all(|token| token.provider == "hunspell:en_US"));
        assert!(response
            .tokens
            .iter()
            .any(|token| token.source_from_utf16 == 9));

        let error = registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![crate::provider::AnalyzeChunk {
                    text: "wrld".to_string(),
                    start_utf16: 0,
                    provider: Some("removed-provider".to_string()),
                    content_mode: AnalyzeContentMode::PlainText,
                }],
                user_dictionary: Vec::new(),
            })
            .expect_err("unknown provider must fail closed");
        assert!(error.contains("Unknown or unavailable routed language provider"));
    }

    #[test]
    fn reports_support_depth_stability_and_independent_capabilities() {
        let registry = SegmentationRegistry::new().expect("registry");
        let capabilities = registry.provider_capabilities().expect("capabilities");
        let khmer = capabilities
            .iter()
            .find(|provider| provider.id == "khmer-segmenter")
            .expect("Khmer capabilities");
        assert_eq!(khmer.support_level, "deep");
        assert_eq!(khmer.version, "0.3.2");
        assert_eq!(khmer.stability, "experimental");
        assert!(khmer.supports_spellcheck);
        assert!(khmer.supports_completion);
        assert!(khmer.has_editing_policy);
        assert!(khmer.supports_corrections);
        let serialized = serde_json::to_value(khmer).expect("serialized capabilities");
        assert_eq!(
            serialized["schemaVersion"],
            PROVIDER_CAPABILITY_SCHEMA_VERSION
        );
        assert_eq!(serialized["scripts"][0], "Khmr");
        assert_eq!(serialized["boundaryQuality"], "dedicated");
        assert!(serialized.get("schema_version").is_none());

        let english = capabilities
            .iter()
            .find(|provider| provider.id == "hunspell:en_US")
            .expect("English capabilities");
        assert_eq!(english.support_level, "enhanced");
        assert_eq!(english.stability, "stable");
        assert!(english.supports_spellcheck);
        assert!(english.supports_completion);
        assert!(!english.has_editing_policy);

        let fallback = catalog_entry(None, &HUNSPELL_CATALOG[0]);
        assert_eq!(fallback.support_level, "basic");
        assert_eq!(fallback.stability, "stable");
        assert!(fallback.supports_spellcheck);
        assert!(fallback.supports_corrections);
        assert!(!fallback.supports_completion);
        assert!(!fallback.has_editing_policy);

        let english_uk = catalog_entry(
            None,
            find_hunspell_spec("en_GB").expect("English UK catalog entry"),
        );
        assert_eq!(english_uk.support_level, "enhanced");
        assert!(english_uk.supports_completion);
        assert!(!english_uk.supports_segmentation);
    }

    #[test]
    fn catalog_exposes_explicit_regional_and_orthographic_variants() {
        let expected = [
            ("de_AT", "de-AT"),
            ("de_CH", "de-CH"),
            ("en_AU", "en-AU"),
            ("en_CA", "en-CA"),
            ("en_ZA", "en-ZA"),
            ("es_AR", "es-AR"),
            ("es_MX", "es-MX"),
            ("es_US", "es-US"),
            ("pt_PT", "pt-PT"),
            ("ca", "ca-ES"),
            ("ca_valencia", "ca-ES-valencia"),
            ("nb_NO", "nb-NO"),
            ("nn_NO", "nn-NO"),
            ("sr", "sr-Cyrl"),
            ("sr_Latn", "sr-Latn"),
            ("sv_SE", "sv-SE"),
            ("sv_FI", "sv-FI"),
        ];
        for (locale, language_tag) in expected {
            let spec = find_hunspell_spec(locale)
                .unwrap_or_else(|| panic!("missing catalog locale {locale}"));
            assert_eq!(spec.language_tag, language_tag);
            assert_eq!(catalog_entry(None, spec).id, format!("hunspell:{locale}"));
        }

        let mut locales = HashSet::new();
        let mut language_tags = HashSet::new();
        for spec in HUNSPELL_CATALOG {
            assert!(
                locales.insert(spec.locale),
                "duplicate locale {}",
                spec.locale
            );
            assert!(
                language_tags.insert(spec.language_tag),
                "duplicate language tag {}",
                spec.language_tag
            );
            assert_eq!(spec.aff_hash.len(), 64, "{} affix checksum", spec.locale);
            assert_eq!(
                spec.dic_hash.len(),
                64,
                "{} dictionary checksum",
                spec.locale
            );
            assert!(spec.aff_size > 0, "{} affix size", spec.locale);
            assert!(spec.dic_size > 0, "{} dictionary size", spec.locale);
            assert!(
                spec.aff_path.ends_with(".aff"),
                "{} affix path",
                spec.locale
            );
            assert!(
                spec.dic_path.ends_with(".dic"),
                "{} dictionary path",
                spec.locale
            );
        }

        assert_eq!(script_for_language_tag("sr-Cyrl"), "Cyrl");
        assert_eq!(script_for_language_tag("sr-Latn"), "Latn");
        assert!(character_matches_language_tag('С', "sr-Cyrl"));
        assert!(!character_matches_language_tag('С', "sr-Latn"));
        assert!(character_matches_language_tag('a', "sr-Latn"));
    }

    #[test]
    fn registry_analyzes_typst_content_only_for_english() {
        let registry = SegmentationRegistry::new().expect("registry");
        let source = r#"#import "chapters/intro-file.typ": template
#include "stories/rabbit-story.typ"
#let previewRoot = true
#set text(font: "Fira Mono")

This paragraph has a recieve typo.
#figure(image("assets/photo-file.png"))[The captin text is checked.]
"#;
        let response = registry
            .analyze_ranges(AnalyzeRequest {
                chunks: vec![crate::provider::AnalyzeChunk {
                    text: source.to_string(),
                    start_utf16: 0,
                    provider: None,
                    content_mode: AnalyzeContentMode::TypstSource,
                }],
                user_dictionary: Vec::new(),
            })
            .expect("analysis");
        let english_tokens: Vec<_> = response
            .tokens
            .iter()
            .filter(|token| token.provider == "hunspell:en_US")
            .collect();

        assert!(english_tokens
            .iter()
            .any(|token| token.source_text == "recieve" && !token.known));
        assert!(english_tokens
            .iter()
            .any(|token| token.source_text == "captin" && !token.known));
        for skipped in [
            "import",
            "chapters",
            "intro",
            "file",
            "typ",
            "include",
            "rabbit",
            "story",
            "previewRoot",
            "true",
            "Fira",
            "Mono",
            "assets",
            "photo",
        ] {
            assert!(
                !english_tokens
                    .iter()
                    .any(|token| token.source_text == skipped),
                "{skipped} should not be spellchecked"
            );
        }
    }
}

#[cfg(test)]
mod license_tests {
    use super::*;

    /// Every provider that ships with Typsastra must declare a known, redistributable license.
    /// This test fails fast if a new provider is registered without setting license().
    #[test]
    fn all_registered_providers_have_licenses() {
        let providers = SegmentationRegistry::new()
            .expect("registry")
            .provider_capabilities()
            .expect("provider capabilities");
        for provider in &providers {
            validate_license(&provider.id, &provider.license).unwrap_or_else(|e| panic!("{}", e));
        }
    }
}
