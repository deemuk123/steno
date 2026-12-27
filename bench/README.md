# Benchmark

`tokens.py` measures what steno does to a fixed set of texts, in bytes and in LLM tokens, and checks that every file is restored exactly.

```bash
pip install tiktoken
cargo build --release
python3 bench/tokens.py                 # the built-in sets
python3 bench/tokens.py my-output.txt   # your own files
```

Tokens are counted with OpenAI's public `o200k_base` tokenizer (`--encoding cl100k_base` for the older one). Other models split text differently, so treat the numbers as a guide.

It prints one table for `pack` on tool output, one for `pack` on prose and code, and two for the older `compress` mode.

## The texts

### `corpus/tool-output/`

Output of ordinary commands, captured once. This is the kind of text `pack` is meant for. Where a file was shortened or differs from what the plain command prints, the table says so.

| File | What it is |
|---|---|
| `cargo-build.txt` | `cargo build --release` of this repository, with one line added at the end by the capture script (`exit=0 secs=34`) |
| `cargo-lock.txt` | this repository's `Cargo.lock` |
| `cargo-metadata.json` | `cargo metadata --format-version 1 --no-deps`, indented |
| `cargo-test.txt` | `cargo test --release` of this repository |
| `cargo-tree.txt` | `cargo tree`, first 200 lines |
| `dpkg-list.txt` | `dpkg -l` on a Linux build machine |
| `find-absolute.txt` | `find` with absolute paths over this repository |
| `find-node-modules.txt` | `find` over a small `node_modules` folder |
| `git-log-stat.txt` | `git log --stat` of this repository with a short format: abbreviated hash and subject only, no author, date or message body |
| `git-ls-files.txt` | `git ls-files` of this repository |
| `grep-absolute.txt` | `grep -rn "fn "` over `src`, absolute paths, first 150 lines |
| `grep-relative.txt` | the same with relative paths, first 150 lines |
| `pip-list.txt` | `pip list` on a Linux build machine |

Several of these files were in use while the rules of `pack` were being worked out, so the total is not a result on unseen text. The tables are measured with `--no-checksum`. The files where nothing is saved stay in. A few lines that named unrelated local software were removed from `dpkg-list.txt` and `pip-list.txt`.

Thirteen files from one machine and one project are a start, not a verdict. Output from other tools and larger projects is welcome: run the script on it and open an issue with the table.

### `corpus/`

Nine short texts written for this benchmark, so they can be shared freely: an abstract, assistant-style prose, a chat log, a clinical note, a Python file, meeting notes, a README, a stack trace and a technical explainer. `pack` leaves all of them unchanged. They are here to show that, and to measure the older dictionary mode.

## Rules for numbers in this project

- Report tokens, and name the tokenizer. Bytes alone say little about LLM cost.
- Include the header, the legend and anything else the output needs.
- Show the cases that get worse next to the ones that get better.
- Every number in the README must come from a command a reader can run.
