# steno

> An experimental tool that shortens text before it goes into your LLM.

> [!WARNING]
> **Experimental. Do not rely on it to restore your original text.** `decompress` does not return an exact copy: it loses capital letters and some whitespace, and with domain packs installed it can corrupt words. Keep your originals. See [Known limitations](#known-limitations).

---

## What is steno?

`steno` is a Rust-based text compression tool for LLM context. It sits between your content and your LLM, making every token count.

Unlike RTK (which compresses command output) and MemPalace (which manages conversation memory), steno compresses **any** text before it reaches the LLM context window — documents, wiki pages, conversation history, prompts, source files.

---

## The Problem

Every token you send to an LLM costs money and burns context window. Most of that text is padded with:
- Structural boilerplate (markdown decoration, redundant whitespace)
- Common verbose phrases ("in order to", "it is important to note that")
- Repeated domain terms that could be abbreviated

RTK solves this for command output. Nothing solves it for everything else.

---

## How It Works

steno applies three compression layers in sequence:

```
Input text
    ↓
[Layer 1] Structural stripping    — remove trailing spaces and repeated blank lines
    ↓
[Layer 2] Pattern substitution    — common LLM phrases → short codes (universal dictionary)
    ↓
[Layer 3] Domain abbreviation     — domain-specific terms → personalized/community abbreviations
    ↓
Compressed output → LLM context window
```

Decompression is approximate today. See [Known limitations](#known-limitations).

---

## The Dictionary

The dictionary is the product. steno ships with a **universal core dictionary** covering common LLM patterns. The community contributes **domain packs**:

| Pack | Coverage | Install |
|------|----------|---------|
| `steno-dict-code` | Programming, stack traces, dev workflow | in this repo, add with `deemuk dict add` |
| `steno-dict-science` | Research papers, methodology, LLM benchmarks | in this repo, add with `deemuk dict add` |
| `steno-dict-medical` | Clinical notes, diagnoses, pharmacology | in this repo, add with `deemuk dict add` |
| *(your domain)* | Anything | `deemuk dict add ./your-pack.toml` |

Users can also run `deemuk learn <path>` to build a **personal extension dictionary** from their own corpus. The more users contribute, the better compression gets for everyone.

---

## Where It Fits

steno is a **standalone tool**. It can also sit alongside RTK and/or MemPalace, but neither is required and there is no built-in integration with either.

### steno alone
```
Your content  ──→  deemuk compress  ──→  LLM context window
```
Compresses documents, wiki pages, prompts, conversation history before they reach the LLM. Best for: anyone feeding large text into an LLM who wants fewer tokens.

---

### steno + RTK *(optional)*
```
Bash commands  ──→  RTK  ──→  compact command output  ──→  LLM
Your text      ──→  steno ──→  compressed prose        ──→  LLM
```
RTK handles structured command output (test results, git diffs, build logs). steno handles unstructured prose. The combination has not been benchmarked.

Best for: developers using Claude Code or similar AI coding assistants.

---

### steno + MemPalace *(optional)*
```
Past sessions  ──→  MemPalace  ──→  relevant memories (semantic search)
                                         ↓
Your content   ──→  deemuk compress  ──→  LLM context window
```
MemPalace retrieves only the memories relevant to your current session. steno compresses those memories further before they enter context. The combination has not been benchmarked.

Best for: anyone using MemPalace for long-running AI sessions or personal knowledge bases.

---

### steno + RTK + MemPalace *(full stack)*
```
Bash output   ──→  RTK        ──→  ┐
Past memories ──→  MemPalace  ──→  ├──→  deemuk compress  ──→  LLM
Documents     ──→  steno      ──→  ┘
```
Every token source is compressed. Command output, memory retrieval, and document context all arrive at the LLM in their most compact form.

Best for: power users running long, complex AI sessions where context window and cost are real constraints.

---

> All integrations are optional. steno works perfectly on its own.

---

## Interfaces

steno ships as three things in one:

| Interface | Use case |
|-----------|----------|
| **CLI** | Pipe text through steno in any workflow |
| **Rust library (crate)** | Import steno into your own tools |
| **MCP server** | Native tool for Claude, Cursor, Windsurf, any MCP-compatible LLM |

---

## MCP Setup

steno works as an MCP server with Claude Code, Cursor, Windsurf, and any MCP-compatible client.

### Claude Code

```bash
claude mcp add steno -- deemuk serve
```

### Cursor / Windsurf

Add to your MCP config file:

```json
{
  "mcpServers": {
    "steno": {
      "command": "deemuk",
      "args": ["serve"]
    }
  }
}
```

### Available MCP tools

| Tool | Description |
|------|-------------|
| `steno_compress` | Compress text to reduce token usage |
| `steno_decompress` | Expand compressed text (approximate, see Known limitations) |
| `steno_stats` | Show savings % without modifying text |

All three tools accept `{ "text": "..." }` as input.

---

## Usage

### Install

```bash
# The crate and command are called deemuk.
# The crate named "steno" on crates.io is an unrelated project.
cargo install deemuk

# Prebuilt v1.0.0 binaries for Linux, macOS and Windows (older; the command in these is `steno`)
# https://github.com/deemuk123/steno/releases/tag/v1.0.0
```

### Compress text

```bash
echo "in order to succeed you must for example practice" | deemuk compress
cat document.md | deemuk compress > document.steno
```

### Decompress

```bash
cat document.steno | deemuk decompress
deemuk decompress document.steno
```

### Check savings without compressing

```bash
cat document.md | deemuk stats
# Example output format; see Measured results for real numbers
# Original:   1240 bytes
# Compressed:  891 bytes
# Saved:       28.1%
```

### Manage dictionary packs

```bash
deemuk dict list
deemuk dict add ./steno-dict-code.toml
deemuk dict remove steno-dict-code
```

### See cumulative compression savings

```bash
deemuk gain
# Example output format
# Steno gain report
# -----------------
# Runs:      47
# Original:  284,102 bytes
# Saved:     91,438 bytes  (32.2%)
```

Every `deemuk compress` run is automatically recorded. `deemuk gain` shows the totals.

### Learn from your own corpus

```bash
# Analyze any text file and track phrase frequencies
deemuk learn ./my-notes.md
deemuk learn ./docs/

# See top phrases not yet in any dictionary
deemuk suggest --min 5 --top 20

# Auto-add all suggestions to your personal dictionary
deemuk suggest --min 5 --add

# Or add one at a time
deemuk dict personal-add "your verbose phrase" "short-code"
```

The more you `learn`, the better `suggest` gets. Personal dictionary entries stack on top of all community packs.

---

## Measured results

Measured in December 2026 on v1.1.0 with only the core dictionary. Sizes are bytes, not tokens, and include the 25-byte header.

| Input | Before | After | Change |
|---|---|---|---|
| Paragraph written to be full of filler phrases | 527 | 420 | 20% smaller |
| This project's design document | 6,695 | 6,719 | slightly larger |
| This project's `src/main.rs` | 16,461 | 16,485 | slightly larger |
| Three-line prose sample | 197 | 213 | 8% larger |

Savings depend on how many dictionary phrases the text contains. Ordinary documents and code may not shrink at all.

---

## Known limitations

- **Decompression is not exact.** Matching ignores case, so "It is important" comes back as "it is important". Trailing spaces and repeated blank lines are removed for good.
- **Domain packs can corrupt text on decompress.** Codes are expanded even inside other words. With all three packs installed, "The Total" comes back as "temperaturehe temperatureotal".
- **Symbols already in your text get expanded.** A literal `→` comes back as "in order to".
- **Short or ordinary text can grow**, because of the header.
- **Decompression needs the same dictionaries** that were installed when the text was compressed. Otherwise it stops with an error.
- **`dict add` takes a local file only**, not a GitHub address.

---

## Status

> **v1.1.0, experimental.** The CLI, MCP server, dictionary packs, `deemuk learn` and `deemuk gain` all run. Exact decompression does not work yet.

### Previous milestones
> Phase 3 complete — MCP server with steno_compress, steno_decompress, steno_stats; works with Claude Code, Cursor, Windsurf.

### Journey Log

| Date | Milestone |
|------|-----------|
| 2026-04-12 | Idea conceived — stenography applied to LLM token compression |
| 2026-04-12 | Core concept approved: 3-layer compression + community dictionary + Rust + 3 interfaces |
| 2026-04-12 | Architecture approved: layered pipeline, TOML dictionary format, codec orchestration |
| 2026-04-12 | Interfaces approved: CLI + Rust crate + MCP server, standalone + optional RTK/MemPalace pairing |
| 2026-04-12 | Dictionary design approved: 3-tier system (core + community packs + personal), open publishing model |
| 2026-04-12 | Error handling approved: fail-safe compression, loud decompression errors, 3-level test strategy |
| 2026-04-12 | Full design complete — moving to implementation planning |
| 2026-04-12 | Phase 1 complete — core Rust crate with 3-layer pipeline, universal dictionary, full test coverage |
| 2026-04-12 | Phase 2 complete — full CLI with compress/decompress/stats/dict commands, cross-platform CI (Windows/Linux/macOS) |
| 2026-04-12 | Phase 3 complete — MCP server with steno_compress, steno_decompress, steno_stats tools; works with Claude Code, Cursor, Windsurf |
| 2026-04-12 | Phase 4 complete — release pipeline (GitHub Actions), contributing guide, steno-dict-code community pack, `deemuk gain` command |

---

## Architecture

```
steno/
  src/
    main.rs              ← CLI entry point
    lib.rs               ← public library API (the crate)
    layers/
      strip.rs           ← Layer 1: structural stripping
      substitute.rs      ← Layer 2: pattern substitution
      abbreviate.rs      ← Layer 3: domain abbreviation
    dictionary/
      core.rs            ← bundled universal dictionary (compiled in)
      loader.rs          ← loads community packs + user extensions
    mcp/
      server.rs          ← MCP server exposing compress/decompress tools
    codec/               ← compress + decompress pipeline orchestration
    learn.rs             ← corpus analysis for `deemuk learn`
    gain.rs              ← cumulative savings tracker
  dictionaries/
    core/
      universal.toml     ← universal pattern dictionary (shipped with binary)
    community/           ← domain packs
```

**Dictionary format:** TOML files — human-readable, diff-friendly, easy to PR.
```toml
# Example entry in universal.toml
"in order to" = "→"
"it is important to note that" = "‼"
"as mentioned above" = "↑"
"the following" = "ff:"
```

The header stores a short hash of the dictionaries used, so `decompress` can detect a mismatch.

---

## Contributing

### Creating Your Own Dictionary

Anyone can create and publish a steno dictionary pack. No permission needed.

**1. Create a TOML file:**
```toml
# steno-dict-mycomain/dict.toml
[meta]
name        = "steno-dict-mydomain"
description = "Abbreviations for [your domain]"
author      = "your-github-username"
version     = "0.1.0"
language    = "en"

[entries]
"your verbose phrase"    = "short"
"another long pattern"   = "abbr"
```

**2. Publish to GitHub** as `github-username/steno-dict-<name>`

**3. Users install it:**
```bash
# download the pack's dict.toml first
deemuk dict add ./dict.toml
```

That's it. No approval needed. The community discovers quality packs organically.

### Dictionary Quality Guidelines *(not rules)*
- Each abbreviation should be readable by an LLM without a decoder
- Prefer symbols and short words over cryptic codes
- Include the `[meta]` block so users know what they're installing
- Test round-trip fidelity before publishing

### Contributing to the Core Dictionary
The universal core dictionary (`dictionaries/core/universal.toml`) accepts PRs. Entries must be truly universal — patterns that appear across all domains and all LLM workflows. Domain-specific terms belong in community packs, not core.

See [`docs/contributing-dictionaries.md`](docs/contributing-dictionaries.md) for full guidelines and [`CONTRIBUTING.md`](CONTRIBUTING.md) for code contributions.

---

## Error Handling

| Scenario | Behaviour |
|---|---|
| Dictionaries differ at decompress | Stops with an error showing both dictionary hashes |
| Input already compressed | Stops with a message and prints no output |

---

## Inspiration

- [Gregg Shorthand](https://en.wikipedia.org/wiki/Gregg_shorthand) — the original stenographic system
- [Pitman Shorthand](https://en.wikipedia.org/wiki/Pitman_shorthand) — phonetic compression for speed writing
- [Vannevar Bush's Memex](https://en.wikipedia.org/wiki/Memex) — associative trails through knowledge
