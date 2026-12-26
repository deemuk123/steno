# steno

An experiment in shortening text before it goes into an LLM, with exact restore.

> [!IMPORTANT]
> **Measured in real tokens, steno does not save anything yet.** On the benchmark in this repository it adds 2 to 3% tokens, and shrinks bytes by 0 to 4% in total. What does work: `decompress` returns your original text byte for byte. A different approach is being tested. See [Measured results](#measured-results) and [What comes next](#what-comes-next).

The crate and the command are called **`deemuk`**. The crate named `steno` on crates.io is an unrelated project.

---

## What it does today

steno replaces common phrases with short codes from a dictionary, and can turn the result back into the exact original.

```console
$ echo "in order to succeed you must for example practice" | deemuk compress
[steno:v2:dict=a5b11cd1]
→ succeed you must e.g. practice
```

The first line is a header. It records which dictionaries were used, so `decompress` can refuse to restore with the wrong ones.

Two marks make the result reversible. `^` before a code means the phrase started with a capital letter. `~` before a word means it already looked like a code in your text, so it is left alone when restoring.

## Measured results

Version 2.0.0, nine short texts from [`bench/corpus`](bench/corpus), tokens counted with OpenAI's `o200k_base` tokenizer. The header is included. Negative means smaller.

Core dictionary only:

| File | Bytes | After | Change | Tokens | After | Change |
|---|---:|---:|---:|---:|---:|---:|
| `abstract.txt` | 1,276 | 1,285 | +0.7% | 255 | 269 | +5.5% |
| `ai_prose.txt` | 2,432 | 2,250 | -7.5% | 492 | 501 | +1.8% |
| `chat.txt` | 2,034 | 2,060 | +1.3% | 637 | 652 | +2.4% |
| `clinical.txt` | 1,271 | 1,296 | +2.0% | 281 | 295 | +5.0% |
| `code.py` | 3,732 | 3,757 | +0.7% | 840 | 854 | +1.7% |
| `meeting_notes.txt` | 2,465 | 2,484 | +0.8% | 574 | 591 | +3.0% |
| `readme.md` | 2,829 | 2,854 | +0.9% | 748 | 762 | +1.9% |
| `stacktrace.txt` | 3,660 | 3,686 | +0.7% | 797 | 812 | +1.9% |
| `tech_explainer.txt` | 1,895 | 1,918 | +1.2% | 342 | 360 | +5.3% |
| **Total** | 21,594 | 21,590 | -0.0% | 4,966 | 5,096 | +2.6% |

With the three packs in [`dictionaries/community`](dictionaries/community) installed, the total is 21,594 to 20,804 bytes (-3.7%) and 4,966 to 5,050 tokens (+1.7%). One file gets cheaper in tokens: `clinical.txt`, by 2.5%.

Why bytes and tokens disagree: a tokenizer already stores a common phrase such as "in order to" in very few tokens, and an unusual code such as `fthrmr:` can take more tokens than the word it replaces. The header costs about 14 tokens on its own.

Reproduce it:

```bash
pip install tiktoken
cargo build --release
python3 bench/tokens.py                # the table above
python3 bench/tokens.py your-file.md   # your own text
```

## When not to use steno

- **To save LLM tokens today.** It does not, as the table shows.
- **To store or send files.** `gzip -9` makes each benchmark text 39 to 65% smaller (try `gzip -9 -c bench/corpus/chat.txt | wc -c`), and larger files shrink more. steno makes the set 0 to 4% smaller in total, handles UTF-8 text only, and has no checksum.
- **For context you send again and again.** Your provider's prompt caching bills repeated input at a fraction of the normal price, with no change to the text.
- **On text already in a conversation.** The MCP tools take text the model has already read, so they cannot reduce what it costs.

## Install

```bash
cargo install --git https://github.com/deemuk123/steno
```

`cargo install deemuk` installs 1.1.0 from crates.io, which is older: its restore is not exact and its documentation claims savings that were never measured in tokens. The prebuilt v1.0.0 release binaries are older still, and their command is `steno`.

## Usage

```bash
deemuk compress notes.md > notes.steno     # or: cat notes.md | deemuk compress
deemuk decompress notes.steno              # prints the exact original
deemuk stats notes.md                      # sizes before and after, in bytes
deemuk gain                                # running total over every compress
```

`stats` and `gain` report bytes, and show growth as a negative saving.

### Dictionary packs

```bash
deemuk dict list
deemuk dict add ./dictionaries/community/steno-dict-code.toml
deemuk dict remove steno-dict-code
deemuk dict personal-add "your long phrase" "ylp"
```

A pack is a TOML file with a `[meta]` block and an `[entries]` table of `"phrase" = "code"`. See [`docs/contributing-dictionaries.md`](docs/contributing-dictionaries.md).

`deemuk learn <file>` records which phrases occur often in a file, and `deemuk suggest` lists candidates for your personal dictionary. It counts phrases across punctuation and line breaks, so some suggestions can never match, and it can propose codes that are ordinary words, which makes other text longer. Treat it as unfinished.

Packs and statistics live in your config folder. Set `STENO_CONFIG_DIR` to try packs in a separate folder without touching your own setup.

### MCP server

```bash
claude mcp add steno -- deemuk serve
```

or, in an MCP config file:

```json
{ "mcpServers": { "steno": { "command": "deemuk", "args": ["serve"] } } }
```

It offers `steno_compress`, `steno_decompress` and `steno_stats`, each taking `{ "text": "..." }`. Read [When not to use steno](#when-not-to-use-steno) first: these tools cannot save context.

### As a library

Add `deemuk` to `Cargo.toml`. The library is imported as `steno`.

```rust
let codec = steno::build_codec();
let packed = codec.compress("in order to test this").unwrap();
assert_eq!(codec.decompress(&packed.text).unwrap(), "in order to test this");
```

## Known limitations

- **Output can be larger than input**, in bytes and usually in tokens.
- **Restoring needs the same dictionaries** that were installed when the text was compressed. Adding a pack or a personal entry changes the dictionary, and text compressed before that stops with a "Dictionary mismatch" error until the change is undone.
- **No integrity check.** If compressed text is edited, `decompress` cannot tell.
- **Text compressed by 1.x** has to be decompressed by the version that wrote it, with the dictionaries it had. For 1.1.0: `cargo install deemuk --version 1.1.0 --root ./steno-1.1`, which keeps it apart from this version. For 1.0.0: the v1.0.0 release binaries. 1.1.0 cannot read 1.0.0 output. Version 2 stops with an error on both.
- **UTF-8 text only.** Binary files are refused.
- **`dict add` takes a local file** whose name ends in `.toml`, not a web address.

## What comes next

A fixed list of English phrases cannot beat a tokenizer that already encodes those phrases cheaply. Early experiments point somewhere else: finding what repeats inside each input (long paths, repeated lines, long identifiers) and giving it a short name for that input only. Unpublished prototypes looked promising on repetitive inputs such as file listings and lock files, and showed nothing on prose. Those prototypes and their inputs are not in this repository yet, so treat this as a hypothesis, not a result. Whether a model reads such text as well as the original is not yet tested either.

The plan:

1. An experiment on real inputs, with a public table and a pass mark: at least 10% fewer tokens on one class of input, legend included, with no drop in the answers a model gives.
2. If it passes, a rebuild around that approach, with a self-describing format and a checksum, so restoring never depends on what is installed.
3. If it fails, this README will say so.

## Contributing

Bug reports and measurements are the most useful contributions right now: run `bench/tokens.py` on your own text and open an issue with the table. See [`CONTRIBUTING.md`](CONTRIBUTING.md), and [`bench/README.md`](bench/README.md) for the rules numbers in this project must follow.

## License

MIT. See [`LICENSE`](LICENSE).
