# Typsastra Headless MCP Language Server (`typsastra-mcp`)

`typsastra-mcp` is a standalone, headless Rust executable that exposes Typsastra's complex-script and multilingual language engines over the [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) (`stdio` JSON-RPC 2.0), along with a headless dictionary management CLI.

It works anywhere—local terminals, CI, SSH sessions, and AI coding assistants—without launching the Typsastra desktop GUI or WebView.

---

## Why Use `typsastra-mcp` with AI Agents?

General-purpose LLMs tokenize text into arbitrary byte-pair (BPE) subwords and frequently struggle with unspaced complex scripts (such as Khmer and Lao) and Typst markup boundaries:
- **Deterministic word segmentation & spellcheck**: Uses Typsastra's embedded Khmer Viterbi segmenter (`.kdict`), ICU4X Lao word tokenizer, and Hunspell dictionaries (`spellbook`) while automatically stripping Typst `#code`, `$math$`, `` `raw` ``, and comments via `scan_typst_content`.
- **Grapheme- & Typst-safe document editing**: Applies atomic edits that preserve BOM and `LF`/`CRLF` line endings, reject edits that slice mid-grapheme-cluster (such as splitting a Khmer consonant from its `coeng` `្` or dependent vowel), and replace words strictly inside Typst prose spans (`whole_token: true` prevents corrupting compound Khmer/Lao words).
- **Unicode & font coverage diagnostics**: Surfaces invisible characters (`ZWSP`, `ZWNJ`, `ZWJ`, `BOM`, bidi isolates), Khmer cluster ordering issues, and exact missing-glyph codepoints across system and `.typsastra` private workspace fonts.
- **Headless dictionary management**: Auto-discovers dictionaries installed by the Typsastra desktop app (`com.typsastra.editor`) and lets you install catalog or custom offline `.aff`/`.dic` Hunspell dictionaries headlessly via CLI or MCP.

---

## Building the Binary

From the repository root:

```bash
bun run mcp:build
```

Or directly with Cargo:

```bash
cargo build --release --manifest-path crates/typsastra-mcp/Cargo.toml
```

The standalone binary is produced at:
- Windows: `crates/typsastra-mcp/target/release/typsastra-mcp.exe`
- macOS / Linux: `crates/typsastra-mcp/target/release/typsastra-mcp`

Khmer (`khmer-segmenter`) and US English (`hunspell:en_US`) are compiled directly into the binary and work with zero external files.

---

## Configuring MCP Clients

Register `typsastra-mcp` in your AI client's `mcpServers` configuration (Claude Code, Cursor, VS Code, Antigravity, etc.):

```json
{
  "mcpServers": {
    "typsastra": {
      "command": "/absolute/path/to/typsastra-mcp",
      "args": ["serve"]
    }
  }
}
```

To pin `typsastra-mcp` to a specific Typst workspace (which also enforces write-path containment to that workspace directory):

```json
{
  "mcpServers": {
    "typsastra": {
      "command": "/absolute/path/to/typsastra-mcp",
      "args": ["serve", "--workspace", "/absolute/path/to/my-typst-project"]
    }
  }
}
```

### Environment Variables & Flags

| Flag / Variable | Purpose |
| :--- | :--- |
| `--workspace <PATH>` | Default Typst project root and enforced write-containment boundary. |
| `--data-dir <PATH>` / `TYPSASTRA_DATA_DIR` | Directory for installed Hunspell dictionaries (defaults to OS app-local data for `com.typsastra.editor`). |
| `--config-dir <PATH>` / `TYPSASTRA_CONFIG_DIR` | Directory for global `settings.json`, `user_dict.txt`, and `terminology.txt` (defaults to OS app-config for `com.typsastra.editor`). |

---

## Headless Dictionary Management (CLI)

You can manage Hunspell and ICU4X-backed dictionaries without opening the desktop app:

```bash
# List bundled, installed, and downloadable catalog dictionaries
typsastra-mcp dict list

# Download, SHA-256 verify, and install catalog dictionaries (e.g. Lao + French)
typsastra-mcp dict install lo_LA fr_FR

# Remove an installed dictionary
typsastra-mcp dict remove fr_FR

# Install a custom offline .aff/.dic dictionary pair
typsastra-mcp dict load-custom \
  --locale custom_lo \
  --aff ./dictionaries/lo.aff \
  --dic ./dictionaries/lo.dic \
  --language-tag lo-LA \
  --display-name "Custom Lao Lexicon" \
  --license "MIT"
```

---

## Available MCP Tools

### Analysis & Inspection Tools
1. **`list_language_providers`** — Lists active language providers, support tiers (`deep`, `enhanced`, `basic`), active `.typsastra` `scriptLanguages` routing, and optionally the full downloadable catalog.
2. **`segment_text`** — Tokenizes Khmer, Lao, or multilingual text (`typstSource` or `plainText`) into word spans with 1-based line/column positions and a `|`-delimited boundary preview.
3. **`check_language`** — Runs Typst-aware spellcheck, Khmer cluster normalization checks, and project terminology validation on inline `text` or a file/directory `path`, returning inline spelling suggestions and hints for uninstalled scripts.
4. **`suggest_words`** — Returns deterministic spelling corrections, prefix completions, known-word checks, and Khmer visual `coeng` (`្ដ`/`្ត`) variants.
5. **`inspect_unicode_text`** — Reports NFC status, invisible characters (`U+200B` ZWSP, `U+200C` ZWNJ, `U+200D` ZWJ, `U+FEFF` BOM, bidi controls), Khmer cluster canonical ordering, and script runs.
6. **`check_font_coverage`** — Checks system and `.typsastra/local.json` private fonts against prose text, a `.typ` file, or a script name, reporting supporting families and exact missing codepoints (`U+XXXX`) for candidate fonts.
7. **`get_project_language_context`** — Reads `.typsastra` `mainFile`, `scriptLanguages`, global/language `terminology.txt`, `user_dict.txt`, and `privateFontDirectories`.
8. **`read_document`** — Reads a UTF-8 document (or line slice) with its SHA-256 `revision`, line count, BOM status, and `LF`/`CRLF` line-ending metadata.

### Document Editing & Dictionary Mutation Tools
9. **`edit_document`** — Applies non-overlapping edits by `old_text` or 1-based `(start_line, start_col, end_line, end_col)` coordinates. Rejects mid-grapheme-cluster slices, verifies optional `expected_revision`, preserves BOM and `LF`/`CRLF`, supports `dry_run`, writes atomically, and returns post-edit language diagnostics on edited lines.
10. **`replace_in_prose`** — Replaces words/phrases strictly inside Typst `MarkupText` prose spans across a file or project folder (never modifying `#code`, `$math$`, `` `raw` ``, `// comments`, `@citations`, or `#labels`). Pass `whole_token: true` for Khmer/Lao so standalone words do not partially match inside compound words.
11. **`normalize_document_unicode`** — Normalizes prose spans in a document (NFC normalization, optional canonical Khmer cluster reordering, stray mid-file BOM removal, and duplicate ZWSP collapsing) with `dry_run` preview support.
12. **`update_project_lexicon`** — Atomically updates `.typsastra/terminology.txt`, `.typsastra/user_dict.txt`, and `.typsastra/config.json` (`scriptLanguages`).
13. **`manage_dictionaries`** — Headlessly lists, installs, removes, or loads custom `.aff`/`.dic` dictionaries directly over MCP and hot-reloads the in-memory `SegmentationRegistry`.
