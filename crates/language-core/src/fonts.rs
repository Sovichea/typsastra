use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemFontCatalog {
    pub all: Vec<String>,
    pub monospace: Vec<String>,
    pub scripts: BTreeMap<String, Vec<String>>,
    pub private_local: Vec<String>,
    pub private_monospace: Vec<String>,
    pub private_scripts: BTreeMap<String, Vec<String>>,
    pub document_all: Vec<String>,
    pub document_scripts: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateFontDirectoryInspection {
    pub path: String,
    pub families: Vec<String>,
    pub collisions: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingCharacterInfo {
    pub character: String,
    pub codepoint: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateFontCoverage {
    pub family: String,
    pub found: bool,
    pub source: Option<String>,
    pub covered: bool,
    pub missing_characters: Vec<MissingCharacterInfo>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FontCoverageReport {
    pub required_character_count: usize,
    pub sample_characters: String,
    pub system_supporting_families: Vec<String>,
    pub private_supporting_families: Vec<String>,
    pub candidate_diagnostics: Vec<CandidateFontCoverage>,
}

pub const SCRIPT_SAMPLES: &[(&str, &[char])] = &[
    ("khmer", &['ក', 'ខ', 'ម']),
    ("arabic", &['ا', 'ب', 'م']),
    ("thai", &['ก', 'ข', 'ม']),
    ("lao", &['ກ', 'ຂ', 'ມ']),
    ("myanmar", &['က', 'ခ', 'မ']),
    ("devanagari", &['क', 'ख', 'म']),
    ("bengali", &['ক', 'খ', 'ম']),
    ("gurmukhi", &['ਕ', 'ਖ', 'ਮ']),
    ("gujarati", &['ક', 'ખ', 'મ']),
    ("tamil", &['க', 'ங', 'ம']),
    ("telugu", &['క', 'ఖ', 'మ']),
    ("kannada", &['ಕ', 'ಖ', 'ಮ']),
    ("malayalam", &['ക', 'ഖ', 'മ']),
    ("sinhala", &['ක', 'ඛ', 'ම']),
    ("tibetan", &['ཀ', 'ཁ', 'མ']),
    ("hebrew", &['א', 'ב', 'מ']),
    ("armenian", &['Ա', 'Բ', 'Մ']),
    ("georgian", &['ა', 'ბ', 'მ']),
    ("ethiopic", &['ሀ', 'ለ', 'መ']),
    ("han", &['中', '文', '字']),
    ("hiragana", &['あ', 'か', 'ま']),
    ("hangul", &['가', '나', '한']),
];

pub fn face_supports_samples(data: &[u8], face_index: u32, samples: &[char]) -> bool {
    ttf_parser::Face::parse(data, face_index)
        .map(|face| parsed_face_supports_samples(&face, samples))
        .unwrap_or(false)
}

pub fn parsed_face_supports_samples(face: &ttf_parser::Face<'_>, samples: &[char]) -> bool {
    samples
        .iter()
        .all(|character| face.glyph_index(*character).is_some())
}

pub fn valid_font(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && matches!(&bytes[..4], b"\0\x01\0\0" | b"OTTO" | b"true" | b"ttcf")
}

#[derive(Default)]
struct FontInventory {
    all: BTreeSet<String>,
    monospace: BTreeSet<String>,
    scripts: BTreeMap<String, BTreeSet<String>>,
}

fn font_inventory(database: &fontdb::Database) -> FontInventory {
    let mut all = BTreeSet::new();
    let mut monospace = BTreeSet::new();
    let mut scripts: BTreeMap<String, BTreeSet<String>> = SCRIPT_SAMPLES
        .iter()
        .map(|(script, _)| ((*script).to_string(), BTreeSet::new()))
        .collect();
    for face in database.faces() {
        let supported_scripts = database
            .with_face_data(face.id, |data, face_index| {
                ttf_parser::Face::parse(data, face_index)
                    .map(|parsed_face| {
                        SCRIPT_SAMPLES
                            .iter()
                            .filter(|(_, samples)| {
                                parsed_face_supports_samples(&parsed_face, samples)
                            })
                            .map(|(script, _)| *script)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        for (family, _) in &face.families {
            all.insert(family.clone());
            if face.monospaced {
                monospace.insert(family.clone());
            }
            for script in &supported_scripts {
                scripts
                    .entry((*script).to_string())
                    .or_default()
                    .insert(family.clone());
            }
        }
    }
    FontInventory {
        all,
        monospace,
        scripts,
    }
}

fn serialized_scripts(
    scripts: BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, Vec<String>> {
    scripts
        .into_iter()
        .map(|(script, families)| (script, families.into_iter().collect()))
        .collect()
}

pub fn list_system_fonts(private_directories: &[PathBuf]) -> SystemFontCatalog {
    let mut system_database = fontdb::Database::new();
    system_database.load_system_fonts();
    let system = font_inventory(&system_database);

    let mut private_database = fontdb::Database::new();
    for directory in private_directories {
        if directory.is_dir() {
            private_database.load_fonts_dir(directory);
        }
    }
    let private = font_inventory(&private_database);

    let mut document_all = system.all.clone();
    document_all.extend(private.all.iter().cloned());
    let mut document_scripts = system.scripts.clone();
    for (script, families) in &private.scripts {
        document_scripts
            .entry(script.clone())
            .or_default()
            .extend(families.iter().cloned());
    }

    SystemFontCatalog {
        all: system.all.into_iter().collect(),
        monospace: system.monospace.into_iter().collect(),
        scripts: serialized_scripts(system.scripts),
        private_local: private.all.into_iter().collect(),
        private_monospace: private.monospace.into_iter().collect(),
        private_scripts: serialized_scripts(private.scripts),
        document_all: document_all.into_iter().collect(),
        document_scripts: serialized_scripts(document_scripts),
    }
}

/// Typst CLI font paths are directories, so expand a selected private folder to
/// the directories that actually contain loadable fonts.
pub fn compiler_private_font_directories(selected: &[PathBuf]) -> Vec<PathBuf> {
    let mut discovered = Vec::new();
    let mut seen = BTreeSet::new();
    for root in selected {
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut contains_font = false;
            let mut entries = entries.flatten().collect::<Vec<_>>();
            entries.sort_by_key(|entry| entry.path());
            let mut children = Vec::new();
            for entry in entries {
                let path = entry.path();
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() {
                    children.push(path);
                } else if file_type.is_file()
                    && path
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .is_some_and(|extension| {
                            matches!(
                                extension.to_ascii_lowercase().as_str(),
                                "ttf" | "otf" | "ttc" | "otc"
                            )
                        })
                    && std::fs::File::open(&path).ok().is_some_and(|mut file| {
                        let mut signature = [0; 4];
                        file.read_exact(&mut signature).is_ok() && valid_font(&signature)
                    })
                {
                    contains_font = true;
                }
            }
            pending.extend(children.into_iter().rev());
            if contains_font {
                let path = dunce::canonicalize(&dir).unwrap_or(dir);
                if seen.insert(path.clone()) {
                    discovered.push(path);
                }
            }
        }
    }
    discovered
}

pub fn inspect_private_font_directory(
    path: &Path,
    configured_private_directories: &[PathBuf],
) -> Result<PrivateFontDirectoryInspection, String> {
    if !path.is_absolute() {
        return Err("Private font directories must use an absolute path.".to_string());
    }
    if !path.is_dir() {
        return Err(format!(
            "The private font directory does not exist: {}",
            path.display()
        ));
    }

    let mut candidate_database = fontdb::Database::new();
    candidate_database.load_fonts_dir(path);
    let candidate = font_inventory(&candidate_database);
    if candidate.all.is_empty() {
        return Err(
            "No supported OpenType, TrueType, or font-collection files were found in this directory."
                .to_string(),
        );
    }

    let mut existing_database = fontdb::Database::new();
    existing_database.load_system_fonts();
    for directory in configured_private_directories {
        if directory != path && directory.is_dir() {
            existing_database.load_fonts_dir(directory);
        }
    }
    let existing = font_inventory(&existing_database);
    let existing_keys: BTreeMap<String, String> = existing
        .all
        .into_iter()
        .map(|family| (family.to_lowercase(), family))
        .collect();
    let collisions = candidate
        .all
        .iter()
        .filter_map(|family| existing_keys.get(&family.to_lowercase()).cloned())
        .collect();

    Ok(PrivateFontDirectoryInspection {
        path: path.to_string_lossy().to_string(),
        families: candidate.all.into_iter().collect(),
        collisions,
    })
}

pub fn font_families_supporting_text(
    families: &[String],
    characters: &str,
    private_directories: &[PathBuf],
) -> Vec<String> {
    let required: Vec<char> = characters
        .chars()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if required.is_empty() {
        return Vec::new();
    }
    let requested: BTreeSet<String> = families
        .iter()
        .map(|family| family.to_lowercase())
        .collect();
    let mut supported = BTreeSet::new();
    let mut database = fontdb::Database::new();
    database.load_system_fonts();
    for directory in private_directories {
        if directory.is_dir() {
            database.load_fonts_dir(directory);
        }
    }
    for face in database.faces() {
        let matching: Vec<String> = face
            .families
            .iter()
            .map(|(family, _)| family)
            .filter(|family| requested.contains(&family.to_lowercase()))
            .cloned()
            .collect();
        if matching.is_empty() {
            continue;
        }
        let covers_text = database
            .with_face_data(face.id, |data, face_index| {
                ttf_parser::Face::parse(data, face_index)
                    .map(|parsed| parsed_face_supports_samples(&parsed, &required))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if covers_text {
            supported.extend(matching);
        }
    }
    supported.into_iter().collect()
}

fn normalize_script_key(script: &str) -> &str {
    match script.trim().to_ascii_lowercase().as_str() {
        "khmr" | "khmer" | "km" => "khmer",
        "laoo" | "lao" | "lo" => "lao",
        "thai" | "th" => "thai",
        "arab" | "arabic" | "ar" => "arabic",
        "hebr" | "hebrew" | "he" => "hebrew",
        "deva" | "devanagari" | "hi" => "devanagari",
        "beng" | "bengali" | "bn" => "bengali",
        "guru" | "gurmukhi" | "pa" => "gurmukhi",
        "gujr" | "gujarati" | "gu" => "gujarati",
        "taml" | "tamil" | "ta" => "tamil",
        "telu" | "telugu" | "te" => "telugu",
        "knda" | "kannada" | "kn" => "kannada",
        "mlym" | "malayalam" | "ml" => "malayalam",
        "sinh" | "sinhala" | "si" => "sinhala",
        "tibt" | "tibetan" | "bo" => "tibetan",
        "mymr" | "myanmar" | "my" => "myanmar",
        "armn" | "armenian" | "hy" => "armenian",
        "geor" | "georgian" | "ka" => "georgian",
        "ethi" | "ethiopic" | "am" => "ethiopic",
        "hani" | "hans" | "hant" | "han" | "zh" => "han",
        "hira" | "hiragana" | "ja" => "hiragana",
        "hang" | "hangul" | "ko" => "hangul",
        _ => script,
    }
}

pub fn check_font_coverage_detailed(
    text: Option<&str>,
    script: Option<&str>,
    candidate_families: &[String],
    private_directories: &[PathBuf],
) -> Result<FontCoverageReport, String> {
    let mut required_set = BTreeSet::new();
    if let Some(script_name) = script {
        let normalized = normalize_script_key(script_name);
        let samples = SCRIPT_SAMPLES
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(normalized))
            .map(|(_, chars)| *chars)
            .ok_or_else(|| {
                let supported = SCRIPT_SAMPLES
                    .iter()
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("Unsupported script '{script_name}'. Supported scripts: {supported}")
            })?;
        required_set.extend(samples.iter().copied());
    }
    if let Some(text) = text {
        for ch in text.chars() {
            if !ch.is_control()
                && !ch.is_whitespace()
                && !matches!(ch, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}')
            {
                required_set.insert(ch);
            }
        }
    }
    if required_set.is_empty() {
        return Err(
            "Provide non-whitespace `text`/`path` or a `script` name to check font coverage."
                .to_string(),
        );
    }

    let required: Vec<char> = required_set.into_iter().collect();
    let sample_preview: String = required.iter().take(64).collect();

    let mut system_db = fontdb::Database::new();
    system_db.load_system_fonts();
    let mut private_db = fontdb::Database::new();
    for dir in private_directories {
        if dir.is_dir() {
            private_db.load_fonts_dir(dir);
        }
    }

    let collect_covered = |db: &fontdb::Database| -> BTreeMap<String, BTreeSet<char>> {
        let mut by_family: BTreeMap<String, BTreeSet<char>> = BTreeMap::new();
        for face in db.faces() {
            let covered_chars = db
                .with_face_data(face.id, |data, face_index| {
                    ttf_parser::Face::parse(data, face_index)
                        .map(|parsed| {
                            required
                                .iter()
                                .copied()
                                .filter(|ch| parsed.glyph_index(*ch).is_some())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            for (family, _) in &face.families {
                by_family
                    .entry(family.clone())
                    .or_default()
                    .extend(covered_chars.iter().copied());
            }
        }
        by_family
    };

    let system_coverage = collect_covered(&system_db);
    let private_coverage = collect_covered(&private_db);

    let system_supporting_families: Vec<String> = system_coverage
        .iter()
        .filter(|(_, chars)| chars.len() == required.len())
        .map(|(family, _)| family.clone())
        .collect();
    let private_supporting_families: Vec<String> = private_coverage
        .iter()
        .filter(|(_, chars)| chars.len() == required.len())
        .map(|(family, _)| family.clone())
        .collect();

    let mut candidate_diagnostics = Vec::new();
    for requested in candidate_families {
        let key = requested.trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        let priv_match = private_coverage
            .iter()
            .find(|(family, _)| family.to_lowercase() == key);
        let sys_match = system_coverage
            .iter()
            .find(|(family, _)| family.to_lowercase() == key);

        let mut covered_union = BTreeSet::new();
        let mut canonical_name = requested.trim().to_string();
        let mut source = None::<String>;
        if let Some((name, chars)) = priv_match {
            canonical_name = name.clone();
            covered_union.extend(chars.iter().copied());
            source = Some("private".to_string());
        }
        if let Some((name, chars)) = sys_match {
            if source.is_none() {
                canonical_name = name.clone();
                source = Some("system".to_string());
            } else {
                source = Some("private+system".to_string());
            }
            covered_union.extend(chars.iter().copied());
        }

        let found = source.is_some();
        let missing_characters: Vec<MissingCharacterInfo> = if found {
            required
                .iter()
                .copied()
                .filter(|ch| !covered_union.contains(ch))
                .map(|ch| MissingCharacterInfo {
                    character: ch.to_string(),
                    codepoint: format!("U+{:04X}", ch as u32),
                })
                .collect()
        } else {
            Vec::new()
        };

        candidate_diagnostics.push(CandidateFontCoverage {
            family: canonical_name,
            found,
            source,
            covered: found && missing_characters.is_empty(),
            missing_characters,
        });
    }

    Ok(FontCoverageReport {
        required_character_count: required.len(),
        sample_characters: sample_preview,
        system_supporting_families,
        private_supporting_families,
        candidate_diagnostics,
    })
}
