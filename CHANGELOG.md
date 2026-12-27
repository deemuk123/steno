# Changelog

## [2.0.0] - Unreleased

### Added

- **`pack` and `unpack`: per-input aliases.** `pack` finds text that repeats inside one input (path prefixes, repeated lines), gives each repeat a short alias and lists the aliases in a legend at the top. The result is kept only if it is at least 5% and 16 tokens smaller, counted with the `o200k_base` tokenizer and with the legend included; otherwise the input is printed unchanged. `unpack` restores the original byte for byte, and `pack` checks that itself before it prints anything packed.
- The packed format is version 3 (`[steno:3 ...]`). It is self-describing: restoring needs nothing but the packed text. The header can carry a checksum, which the command line adds by default.
- An alias always stands for a whole unit and never cuts through a time, a date or a grouped number. Hashes, long numbers, times and stand-alone version numbers are never aliased.
- `pack` does a fixed amount of work for an input, so its output does not depend on the machine, and `unpack` restores at most 64 MiB (`unpack_with_limit` for another limit).
- `unpack --strict` fails on text without a steno header.
- **`init`, `doctor`, `uninstall` and `hook`: use steno from Claude Code.** `init` adds two hooks to Claude Code's settings. After a shell command or a search, the output is packed if that saves tokens; before a tool runs, a call with an alias the model copied into a command, a path, a search or a subagent's prompt is stopped once, and the model is told what the alias stands for. What a tool is given is never rewritten, and the same call sent again runs as it is. `doctor` checks the setup, `uninstall` removes it, and `STENO_OFF=1` switches it off.
- `deemuk init --copilot`, `doctor --copilot` and `uninstall --copilot`: the same two hooks for GitHub Copilot CLI, kept in a hook file of steno's own (`~/.copilot/hooks/steno.json`, or `.github/hooks/steno.json` at the top of the repository with `--project`). `deemuk hook` answers Copilot's events in Copilot's shape.
- Library: `steno::hook`, the logic behind the hook, for other programs that sit between a model and its tools.
- Library: `steno::pack::{pack, pack_with, unpack, unpack_with_limit, PackOptions, TokenCounter}`. The built-in tokenizer is the cargo feature `o200k`, on by default.
- `bench/corpus/tool-output`: thirteen real tool outputs. `bench/tokens.py` now measures `pack` on them: 39,385 to 35,089 tokens (-10.9%), with six files unchanged.
- `bench/reading.py`, a reading test: it asks a model the same checkable questions on original and on packed text and prints a table. First results are in `bench/README.md`.
- `web/`: a page that runs `pack` in the browser, built from the same source files as the command-line program and checked against it byte for byte. A workflow publishes it with GitHub Pages.

### Fixed

- `decompress` no longer crashes on a header with nothing after it.
- `stats` and `gain` show growth as a negative saving. They used to show 0%.
- Messages name the installed command, `deemuk`. They used to tell you to run `steno`, which is not installed.
- `dict remove` refuses names that point outside the packs folder.
- Output piped into a program that stops reading early (`| head`) ends quietly, for every command.
- `dict add` accepts only file names ending in `.toml` and refuses to overwrite an installed pack. It used to report "Installed" for files that were never loaded, and to replace a pack of the same file name without warning.
- A compress run whose output could not be written is no longer counted in `gain`.
- The MCP server reports its own name and version, and a failing tool is marked as an error.
- **`decompress` now returns the exact original text.** It used to lose capital letters, trailing spaces and repeated blank lines, and to expand codes inside other words ("The" could come back as "temperaturehe").
- `steno_compress` (MCP) no longer appends a statistics comment, which ended up in the restored text.
- Dictionary packs load in a fixed order, so the same packs give the same dictionary hash on every machine.

### Changed

- The README leads with `pack` and its measured results. The fixed phrase dictionary (`compress`, `decompress`) is described as the older mode and is frozen.
- The binary is about 34 MB larger, because the tokenizer data is built in.
- **Breaking:** the compressed format is now `v2`. Text compressed by 1.x must be decompressed with the 1.x version that wrote it; newer versions stop with an error that says so.
- **Breaking:** `StenoError` has two new variants, `OldFormat` and `NotCompressed`.
- **Breaking:** `GainStats::bytes_saved` returns `i64`, so it can be negative.
- `stats` prints to standard output, shows the difference in bytes, and says that it counts bytes, not tokens.
- New: the `STENO_CONFIG_DIR` environment variable replaces the config folder.
- New: `bench/tokens.py --pack FILE` measures your own pack.
- Warnings about unreadable packs start with `warning:` instead of `steno:`.
- The README, crate description and help text no longer claim token savings. The README now carries a token table produced by `bench/tokens.py`, including the cases that get worse.
- Removed launch drafts, planning notes and an HTML report whose figures were never measured in tokens.
- The published crate no longer contains local build settings or repository housekeeping files.
- The automatic tests also check formatting and lints.
- Compression keeps all whitespace. Phrases match only when written as in the dictionary or with a capital first letter.

## [1.1.0] - 2026-05-16

### Added

- **Core dictionary expansion** — `dictionaries/core/universal.toml` grew from 20 to ~210 entries across 8 labeled categories: LLM reasoning/hedging, verbose filler (AI-speak), transition language, causal connectives, temporal phrases, discourse markers, technical prose, and conversation meta. Expected prose savings improve from 25–40% toward 45–55%. *(Note added in 2.0.0: these figures were never measured in tokens. Measured results are in the README.)*
- **Collision-safe `suggest_code()`** — `deemuk suggest` and `deemuk suggest --add` now detect code conflicts. When a generated code is already taken (e.g., both "machine learning model" and "maximum likelihood method" would produce `mlm`), the second gets `mlm2`, the third `mlm3`, and so on up to `mlm9`. Renamed codes are annotated in output: `[renamed: mlm → mlm2]`. No more silent overwrite of personal.toml entries.
- **Test coverage** — 4 new tests for `suggest_code()` collision handling (50 total, up from 46).

### Fixed

- `test_missing_file_returns_default` flaky test in `gain.rs` — isolated each test to its own temp path via atomic counter, eliminating a race condition when tests ran in parallel.

## [1.0.0] - 2026-04-16

Initial release. Three-layer compression (strip → substitute → abbreviate), CLI (`compress`, `decompress`, `stats`, `gain`, `learn`, `suggest`, `dict`, `serve`), MCP server, and community dictionary packs for code, science, medical, and AI-social domains.
