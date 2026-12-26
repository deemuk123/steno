# Contributing Dictionaries

Anyone can create and publish a steno dictionary pack. No permission needed.

> **Before you invest time:** packs make text shorter in bytes, but measured in LLM tokens the bundled packs made the benchmark more expensive overall, and only one of its nine files cheaper (see the README's measured results). A short code is not automatically a cheap one: `fthrmr:` costs more tokens than "furthermore". Check your pack with `python3 bench/tokens.py --pack your-pack.toml your-sample.txt` before publishing numbers. The command is `deemuk`.

---

## Quick Start

### 1. Create a TOML file

```toml
[meta]
name        = "steno-dict-mypack"
description = "Short description of what domain this covers"
author      = "your-github-username"
version     = "0.1.0"
language    = "en"

[entries]
"your verbose phrase"         = "short"
"another long pattern"        = "abbr"
"it is recommended that you"  = "rec:"
```

### 2. Test it locally

```bash
deemuk dict add ./steno-dict-mypack.toml
echo "your verbose phrase" | deemuk compress
echo "your verbose phrase" | deemuk compress | deemuk decompress
```

The last command always prints your original text. What can go wrong is that an entry is ignored: if the output of the second command still shows your phrase, check it against the entry rules below.

### 3. Publish to GitHub

Create a repo named `steno-dict-<name>` (e.g. `steno-dict-code`, `steno-dict-medical`).

Keep the file named after the pack, `steno-dict-<name>.toml`. Packs are installed under their file name, and a second pack with the same file name is refused.

### 4. Users install it

```bash
# after downloading the file
deemuk dict add ./steno-dict-<name>.toml
```

---

## Dictionary Quality Guidelines

These are guidelines, not rules. The community decides what's good.

### DO

- **Make abbreviations readable by an LLM without a decoder.** `"machine learning"` → `"ML"` is good. `"machine learning"` → `"x7q"` is not.
- **Count tokens, not letters.** Run `python3 bench/tokens.py --pack your-pack.toml sample.txt` and compare its two tables.
- **Prefer short common words over symbols and invented codes.** A common word is usually one token. A rare symbol such as `∴` is often two.
- **Target truly verbose phrases.** The best entries are phrases you'd never write concisely yourself but that appear constantly in your domain.
- **Check that every entry is used.** Restoring is always exact, but an entry that breaks the rules below is silently ignored.
- **Include the `[meta]` block** so users know what they're installing.

### AVOID

- **Single-word abbreviations.** `"the"` → `"t"` breaks LLM comprehension.
- **Abbreviations that collide with common symbols.** If `"→"` is used in code, don't use it for text substitution.
- **Overly broad patterns.** `"is"` → `"i"` would corrupt code, identifiers, and prose.
- **Domain-specific terms in the universal core.** If it only applies to one field, it belongs in a community pack.

---

## Entry Format Rules

Each entry must satisfy:

1. **Pattern** (left side): the full phrase to match. It matches only when written exactly as in the dictionary, or with a capital first letter ("In order to"). Other capitalization is left alone, so that restoring is exact.
2. **Code** (right side): the short replacement. It must be shorter than the phrase in bytes, contain no spaces, and not start with `^` or `~`. Entries that break these rules are ignored.
3. **One code per phrase.** If two phrases share a code, only the alphabetically first phrase is used.
4. **Longest match wins.** `"in order to"` and `"in order"` can both be present; the longer phrase is tried first.
5. **No empty strings.** Both pattern and code must be non-empty.

```toml
[entries]
# Good — clear, readable, unique codes
"in order to"                  = "→"
"it is important to note that" = "‼"
"with respect to"              = "re:"
"as a result of"               = "∴"

# Bad — cryptic, too short, breaks prose
"the"    = "t"       # Too broad
"is"     = "i"       # Too broad
"result" = "r7x"     # Cryptic code
```

---

## Naming Convention

| Pack name | Domain |
|-----------|--------|
| `steno-dict-code` | Programming, stack traces, error messages |
| `steno-dict-medical` | Clinical notes, diagnoses, pharmacology |
| `steno-dict-legal` | Contracts, case law, legal documents |
| `steno-dict-science` | Research papers, methodology, citations |
| `steno-dict-finance` | Financial reports, market language |
| `steno-dict-<yourdomain>` | Whatever you need |

---

## Contributing to the Core Dictionary

The universal core (`dictionaries/core/universal.toml`) accepts PRs for entries that are:

- **Truly universal** — appear across ALL domains and LLM workflows, not just one field
- **Safe** — won't collide with code, identifiers, or structured data
- **High-frequency** — phrases that appear constantly in natural language prompts

Domain-specific terms belong in community packs, not core. When in doubt, make a community pack.

**To submit a core entry:**
1. Fork the repo
2. Add your entry to `dictionaries/core/universal.toml`
3. Run `cargo test` — the round-trip test will catch any conflicts
4. Open a PR with a brief explanation of why the entry is universal

---

## Testing Your Dictionary

Before publishing, run these checks:

```bash
# 1. Install your pack
deemuk dict add ./your-pack.toml

# 2. Test compression
echo "your test phrase" | deemuk compress

# 3. Test round-trip fidelity (output must match input exactly)
echo "your test phrase" | deemuk compress | deemuk decompress

# 4. Test stats
echo "your test phrase" | deemuk stats

# 5. Test with a real document from your domain
cat sample-document.txt | deemuk compress | deemuk decompress > restored.txt
diff sample-document.txt restored.txt  # should be empty
```

---

## Example Packs

See `dictionaries/community/` for reference implementations:

- `steno-dict-code.toml`: programming and software engineering terms
- `steno-dict-science.toml`: research papers and methodology
- `steno-dict-medical.toml`: clinical notes

---

## Questions?

Open an issue on GitHub with the label `dictionary`.
