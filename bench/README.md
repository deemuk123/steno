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

## The reading test

Fewer tokens are worth nothing if the model reads the packed text worse. `reading.py` checks that, for any model you can reach from a command line.

```bash
cargo build --release
python3 bench/reading.py questions                    # what would be asked, with the expected answers
python3 bench/reading.py run --runner "CMD"           # ask, and print a table
python3 bench/reading.py run --runner "CMD" --out answers.json my-output.txt
python3 bench/reading.py run --runner "CMD" --depth 4   # four times as many questions per text
```

`CMD` is any command that reads a prompt on standard input and prints the model's reply. The script uses nothing but the Python standard library.

For every text that `pack` makes smaller it writes a few questions whose answers a program can check: give the whole line that contains a word, give the line that comes after a given line, count the lines that contain a word. Most questions are about lines an alias changed. It asks the model the same questions twice, with the original text and with the packed text, in a prompt that is otherwise the same. Nothing in the prompt explains the packed form. The header line that `pack` writes is all the model gets, as in real use.

An answer is right only if it is the line as it reads in the original. For the packed text the table also shows how many answers would be right if the aliases in them were written out (the model found the line but answered in the short form), and how many answers have an alias left in at all.

The questions come from the text by fixed rules with no random choices, so the same text always gives the same questions. What this test does not cover: tasks of many steps, edits, and anything a question about single lines cannot show. A model that passes it has shown it can look things up in packed text, not that it works as well in every way.

### First results

Run on 2026-12-27 with `--depth 4` on the tool-output set: 174 questions over the 7 files that pack, on two current models from one vendor, a large one and a small one. One run each, so read the small differences as noise.

| Model | Right on the original | Right on the packed form | Right if the aliases are written out | Alias left in |
|---|---:|---:|---:|---:|
| Large | 174 | 174 | 174 | 0 |
| Small | 158 | 138 | 170 | 32 |

The large model answered every question the same on both forms, and always with the full text.

The small model found the right line in the packed text at least as often as in the original (170 against 158; most of the gap is one file, `cargo-lock.txt`, where it lost its place in the original 15 times and in the packed text once). But in 32 answers it gave the line the way the packed text shows it, with `§6` where the path belongs. It also counted one line too many in three count questions, where the word asked for was part of an alias and so stood once in the list of aliases.

So a small model reads packed text fine and sometimes speaks in it. In a coding assistant the hook stops a tool call with such an alias in it and tells the model what it stands for, but an answer to a person can still carry one. That is a real limit, and it is listed in the main README.

## Rules for numbers in this project

- Report tokens, and name the tokenizer. Bytes alone say little about LLM cost.
- Include the header, the legend and anything else the output needs.
- Show the cases that get worse next to the ones that get better.
- Every number in the README must come from a command a reader can run.
