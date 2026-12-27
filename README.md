# steno

Shortens repetitive text before it goes into an LLM, keeps the result only when it really has fewer tokens, and restores the original byte for byte.

> [!IMPORTANT]
> **What is measured:** on 13 real tool outputs (file listings, search results, a lock file, build and test logs) `pack` gives 11% fewer tokens in total, between 0 and 34% per file, and it never makes a text larger. Nine short prose and code samples come back unchanged.
>
> **What is not measured yet:** whether a model answers as well from packed text as from the original. Until that test is published, treat steno as an experiment.

The crate and the command are called **`deemuk`**. The crate named `steno` on crates.io is an unrelated project.

---

## What it does

`pack` looks for text that repeats inside one input, such as a long path prefix or a repeated line. Each repeat gets a short alias, and a legend at the top says what every alias stands for.

```console
$ find /home/user/steno -type f | sort | deemuk pack --no-checksum
[steno:3 §] Each §N below stands for the text listed after §N= here.
§1=/home/user/steno

§1/.cargo/config.toml
§1/.gitattributes
§1/.github/ISSUE_TEMPLATE/bug_report.md
§1/.github/ISSUE_TEMPLATE/dictionary_pack.md
...
```

`deemuk unpack` turns that back into the exact original.

Four rules hold for every input:

1. **Exact.** `unpack` returns the original byte for byte. `pack` checks this itself on every run before it prints a packed form.
2. **Never worse.** The packed form, legend and header included, is counted with a real tokenizer (`o200k_base`). If it is not at least 5% and 16 tokens smaller, the input is printed unchanged, with no header.
3. **Stable.** The same input always gives the same output.
4. **Nothing else.** No network, no files written, no state kept between runs.

And three rules keep the result readable:

- **An alias stands for a whole unit.** It starts and ends at a space, a path separator, a quote, a bracket or one of `= : , ; |` (and may end before `#` or `?`). It never cuts into a word, a dotted name or a file extension, and it never cuts between digits joined by `:`, `,` or `/`, so a time, a date or a number such as `1,048,576` stays in one piece.
- **Some text is never aliased:** hashes (seven or more hexadecimal characters with a digit and a letter among them), numbers of six digits or more, times of day, text that is mostly digits, and version numbers that stand on their own (`1.0.230`, `^1.0.230`, `serde@1.0.230`). A version inside a directory name, as in `/usr/lib/python3.11/site-packages`, can be part of an aliased path.
- **No near twins in the legend.** If two candidates differ in one or two characters, or only in their numbers, only the first gets an alias.
- **A body line never looks like a legend line.** Where the original has `=` right after an aliased text, the body reads `§1;=`, not `§1=`.

These rules are checked by tests, and they are narrower than "nothing a reader could trip over": for example, an alias can end before the `:` of a qualified name such as `fo:text-align`, and a single quote can open inside an alias and close after it.

## Measured results

Tokens counted with OpenAI's `o200k_base` tokenizer. Header and legend are included. Negative means smaller.

`pack` on real tool output, from [`bench/corpus/tool-output`](bench/corpus/tool-output):

| File | Bytes | After | Change | Tokens | After | Change |
|---|---:|---:|---:|---:|---:|---:|
| `cargo-build.txt` | 3,194 | 3,194 | +0.0% | 1,255 | 1,255 | +0.0% |
| `cargo-lock.txt` | 37,114 | 27,497 | -25.9% | 14,078 | 11,870 | -15.7% |
| `cargo-metadata.json` | 9,025 | 7,582 | -16.0% | 1,671 | 1,414 | -15.4% |
| `cargo-test.txt` | 7,377 | 6,563 | -11.0% | 1,967 | 1,820 | -7.5% |
| `cargo-tree.txt` | 8,703 | 8,703 | +0.0% | 3,353 | 3,353 | +0.0% |
| `dpkg-list.txt` | 19,694 | 19,694 | +0.0% | 4,617 | 4,617 | +0.0% |
| `find-absolute.txt` | 2,159 | 1,538 | -28.8% | 660 | 526 | -20.3% |
| `find-node-modules.txt` | 7,495 | 3,976 | -47.0% | 2,049 | 1,357 | -33.8% |
| `git-log-stat.txt` | 4,755 | 4,755 | +0.0% | 1,236 | 1,236 | +0.0% |
| `git-ls-files.txt` | 1,139 | 1,139 | +0.0% | 330 | 330 | +0.0% |
| `grep-absolute.txt` | 13,065 | 10,613 | -18.8% | 3,956 | 3,384 | -14.5% |
| `grep-relative.txt` | 10,515 | 9,044 | -14.0% | 3,202 | 2,916 | -8.9% |
| `pip-list.txt` | 3,197 | 3,197 | +0.0% | 1,011 | 1,011 | +0.0% |
| **Total** | 127,432 | 107,495 | -15.6% | 39,385 | 35,089 | -10.9% |

The table is measured with `--no-checksum`, which is how text for a model should be packed; the default checksum adds 5 to 8 tokens to each packed file (35,135 tokens in total, 10.8% smaller). Several of these files were in use while the rules were being worked out, so this is not a result on unseen text; run the script on your own output before you trust it. Six of the thirteen files come back unchanged. That is the "never worse" rule at work: package tables, dependency trees and build logs repeat little except version numbers, which steno does not touch.

`pack` on the nine prose and code texts in [`bench/corpus`](bench/corpus): every file comes back unchanged, 4,966 tokens before and after. Short prose does not repeat long phrases often enough for a legend to pay for itself. That is a result for these nine texts, each under 4 KB, not a rule: a long source file with many repeated lines, or a long document that repeats a phrase, does get packed.

Counted with the older `cl100k_base` tokenizer the tool-output total is 10.5% smaller. The totals agree closely, but single files differ by up to 7 points (`find-absolute.txt` is 20.3% smaller with one and 13.2% with the other). Other model families split text differently again, and the "never worse" decision is made with `o200k_base` only.

Reproduce it:

```bash
pip install tiktoken
cargo build --release
python3 bench/tokens.py                # every table in this README
python3 bench/tokens.py your-file.txt  # your own text
```

## What is not known yet

- **How well models work from packed text beyond looking things up.** steno can prove that its own `unpack` restores every byte. It cannot prove that a model looking at `§1/src/main.rs` understands it as well as the full path, and other projects that tried aliasing ran into trouble on structured text. A first reading test is in: 174 lookup questions on 7 tool outputs, each asked on the original and on the packed text, with two models. The large model answered all 174 the same on both. The small model found the right line as often, but gave 32 of its answers in the short form, with `§6` where the path belongs. Tasks of several steps have not been tested. The method, the numbers and how to run it on your own model are in [`bench/README.md`](bench/README.md#the-reading-test).
- **What it does to a bill.** Input that is sent again on every turn of a conversation is usually billed at a cached rate, and tool output is a small share of what a coding assistant sends. Fewer tokens in one tool result is not the same as a smaller bill. The honest claim is room: repetitive output takes less of the context window.
- **Token counts for model families without a public tokenizer.**

## When not to use steno

- **On prose or chat.** There is rarely anything to gain, and `pack` hands such text back unchanged.
- **On text a model will edit, such as source code.** An edit needs the exact original text in front of the model, and `pack` does alias source files that repeat whole lines. Nothing in `pack` tells source code from other text; keep it away from files that will be edited.
- **To store or send files.** `gzip -9` makes the prose and code texts 39 to 65% smaller and the tool outputs 59 to 90% smaller. steno is for text a model reads, not for archives.
- **For context you send again and again.** Your provider's prompt caching bills repeated input at a fraction of the normal price, with no change to the text.

## Install

```bash
cargo install --git https://github.com/deemuk123/steno
```

`cargo install deemuk` installs 1.1.0 from crates.io, which is older: it has no `pack`, its restore is not exact, and its documentation claims savings that were never measured in tokens. The prebuilt v1.0.0 release binaries are older still, and their command is `steno`.

## Usage

```bash
deemuk pack listing.txt > listing.packed   # or: some-command | deemuk pack
deemuk unpack listing.packed               # prints the exact original
deemuk pack --stats listing.txt >/dev/null # token counts and the aliases, on stderr
deemuk init                                # let Claude Code pack long tool output itself
deemuk init --copilot                      # the same for GitHub Copilot CLI
```

| Option | Effect |
|---|---|
| `--no-checksum` | Leave the checksum out of the header. Saves a few tokens; use it for text that goes straight to a model. |
| `--no-note` | Leave out the sentence in the header that explains the aliases to the reader. |
| `--stats` | Print token counts and the legend to stderr. |
| `unpack --strict` | Fail if the text does not begin with a steno header, instead of printing it as it is. |

By default the header carries a checksum of the original (`sum=` followed by eight hex digits), and `unpack` stops with an error if the legend or the body was changed after the text was packed.

Text that `pack` left unchanged has no header, and `unpack` prints such text as it is. So `unpack` can always be run on the output of `pack`. The other side of that: if the header line itself is cut off or damaged, `unpack` cannot tell the text was packed and prints it as it is, with a warning when it still looks packed. Use `--strict` where you know the text was packed. A byte-order mark in front of the header, which some Windows editors add, is ignored.

`unpack` restores at most 64 MiB, so that a small crafted file cannot fill the memory.

### With Claude Code

`pack` only helps if the model reads the packed form, and nobody wants to run a command by hand for every listing. `deemuk init` connects steno to Claude Code through two hooks:

- **After a shell command or a search,** the output is packed if that saves tokens, and the model reads the packed form. Output that would not get smaller is left exactly as it was.
- **Before a tool runs,** a call with an alias in it is stopped once, and the model is told what the alias stands for. If the model types `cat §1/main.rs` after reading a packed listing, the command does not run with a path that does not exist: the model gets one line per alias (`§1 stands for: /home/me/project/src`) and sends the call again with the full text. steno never rewrites what a tool is given. This check is made in shell commands, in the paths and patterns of Claude Code's own file and search tools, and in the prompt handed to a subagent. Everything else is not looked at: the text a tool writes into a file, because a `§1` there may be your own, and the whole input of any tool steno does not know, such as a tool from an MCP server.

```bash
deemuk init            # adds the two hooks to ~/.claude/settings.json
deemuk init --print    # shows the new settings file without writing it
deemuk init --project  # .claude/settings.json of the folder you are in instead
deemuk doctor          # checks the setup and runs the hook on a sample
deemuk uninstall       # takes the two hooks out again
```

`init` keeps every other setting, the order of the keys and the file's permissions; the file is written again as indented JSON. The first time it changes the file, it keeps a copy of it as it was next to it (`settings.json.before-steno`). Your own settings file may be a link to a file kept elsewhere, and stays one. With `--project`, steno looks for links first, because a repository you cloned can carry links that point at your own files: if the settings file or a folder above it is a link, it stops and changes nothing. That check is made once, before the work, so it does not protect against a program that swaps folders in the project while `init` runs. A settings file marked read-only is not replaced. The hooks take effect in the next session. Run `deemuk init` again after you move the program. To switch the hooks off without uninstalling, set `STENO_OFF=1` in the environment.

What to know before you turn it on:

- **It needs Claude Code 2.1.121 or newer,** the first version in which a hook can replace the output of a built-in tool. `deemuk doctor` checks this.
- **Only shell output and search results are packed.** A file the model reads is never packed, because it may edit that file next and an edit needs the exact text. A file printed with `cat` in a shell command is shell output, though, and is packed if it repeats enough.
- **The output of a failed command is not packed.** Claude Code does not let a hook replace it.
- **Output over 256 KB is left alone,** and the hook gives up after 10 seconds. Whatever goes wrong inside it, the tool call goes on as if steno were not installed.
- **A call can be stopped, once.** An alias stands for text from tool output, and steno does not paste such text into a command, a path or a pattern for the model: a folder named `Application Support` would turn one argument into two, a file name with `$(...)` in it would run as code, and a `§1` in text that came from somewhere else may not mean this session's `§1` at all. So the call is stopped before it runs, the model is told what each alias in it stands for, and the model writes the call again in full. That costs one extra turn for each such call.
- **The same call sent again runs as it is.** If the model, or you, mean the characters `§1` themselves (a search for `§1` in a contract, say), sending the unchanged call a second time lets it through untouched. The same call means the same tool with the same text in the fields steno looks at; what a tool writes into a file is not part of it. steno remembers the last 64 calls it stopped in a session for this, and asks again if the session has since handed out another alias that occurs in the call.
- **Alias numbers go on through a session and none is used twice,** so `§3` means one thing from the first packed result to the last. To do that the hook keeps one small file per session in steno's config folder (`sessions/<session id>.json`) with the aliases it handed out, which are pieces of your tool output such as path prefixes. A session file holds the newest 5,000 aliases; a call with an older one is no longer stopped. Files not used for 45 days are removed, and nothing leaves your machine. If a session file cannot be read or saved, the hook does nothing for that call and does not start the numbers again. `uninstall` removes the session files once no steno hooks are left in your user settings or in the folder you run it in. It cannot see hooks you set up in other projects.
- **An alias the model writes into a file stays there.** If the model copies `§1` into the text of an edit or of a new file, steno cannot tell it from a `§1` of your own and leaves it. An edit that searches for such text fails, and the model sees that. A new file would hold the short form. In the reading test a small model left aliases in 32 of 174 answers, so watch for this with small models.
- **It has been tried by hand, and measured only on lookups.** In hand-run sessions on Claude Code 2.1.358 a small model read a packed listing and opened the right file from it, writing the path out in full by itself. Told to copy a line with its aliases into a command, it had the call stopped, received the reason word for word, sent the same call again (which ran as it was and failed, as the path does not exist), and then sent it with the full path. How often a model needs the extra turn in real work has not been counted. The [reading test](bench/README.md#the-reading-test) covers looking things up in packed text. Whether models work as well from packed output across long tasks is not measured.

### With GitHub Copilot CLI

The same two hooks, for GitHub's command-line assistant:

```bash
deemuk init --copilot            # writes ~/.copilot/hooks/steno.json
deemuk init --copilot --print    # shows that file without writing it
deemuk init --copilot --project  # .github/hooks/steno.json at the top of this repository instead
deemuk doctor --copilot          # checks the setup and runs the hook on a sample
deemuk uninstall --copilot       # deletes the file again
```

Copilot CLI reads every hook file in its hooks folder, so steno keeps a file of its own there and never edits one of yours. If a `steno.json` is already there and it is not exactly what steno writes, because someone else wrote it or you changed it by hand, `init` stops and changes nothing, and `uninstall` leaves it where it is. `/env` inside a Copilot session lists the hooks it loaded.

What is different from Claude Code:

- **The output of the shell, of searches and of file listings is packed** (Copilot's `bash`, `powershell`, `grep` and `glob` tools). A file the model reads with `view` is never packed, for the same reason as above.
- **A call is stopped for an alias in the input of Copilot's own tools:** the command of `bash` and `powershell`, the path of `view`, `create` and `edit`, what `grep` and `glob` look for and where, and the prompt of `task`. The text `create` and `edit` put into a file, and the whole input of any other tool, are not looked at. The rule is the one above: stopped once, never rewritten, and the same call sent again runs. Copilot hands the reason to the model.
- **Copilot refuses a tool call when a hook that runs before it fails.** steno's hook line is written so that it cannot fail: if the program was moved or deleted the line does nothing, and whatever the program does, the line ends well. Run `deemuk init --copilot` again after you move or reinstall `deemuk`.
- **A project's hook file goes to the top of the repository,** wherever in it you run `init --copilot --project`, because that is the only place Copilot reads it from. Outside a repository it goes into the folder you are in. Copilot runs a project's hooks once you trust the folder.
- **A project's hook file names `deemuk` by its full path on your machine.** Commit it only if everyone who uses the repository has `deemuk` in the same place.
- **It has been tried with a stand-in for the model, not with a real one, and only on Linux.** Copilot CLI 1.0.129 was run offline against a scripted model: the stand-in received the packed listing and copied a line with two aliases into a `cat` command. The call was stopped and the reason reached the stand-in; the command it then sent with the full path ran, and in a second run the unchanged command sent again ran as it was. How well the models behind Copilot work from packed output has not been tried. On Windows the PowerShell line is run by the automatic tests through `powershell` and `pwsh`, not through Copilot itself.

Sessions of both assistants keep their aliases in the same folder, so `uninstall` leaves that folder alone while it can still see steno's hooks for either assistant, in your user configuration or in the folder you run it in.

### In the browser

[`web/`](web/) holds a page that runs `pack` on text you paste and shows the result with its token counts. The engine is the same source as the command-line program, compiled to WebAssembly, and a test compares the two byte for byte. Nothing you paste leaves your machine. [`web/README.md`](web/README.md) says how to build it; `.github/workflows/pages.yml` publishes it with GitHub Pages.

### As a library

Add `deemuk` to `Cargo.toml`. The library is imported as `steno`.

```rust
use steno::pack::{pack, unpack, PackOptions};

let listing: String = (0..40).map(|i| format!("/home/user/project/src/file{i}.rs\n")).collect();
let packed = pack(&listing, &PackOptions::default());
assert!(packed.changed);
assert_eq!(unpack(&packed.text).unwrap(), listing);
```

`pack_with` takes any `TokenCounter`, so the "never worse" decision can be made with a tokenizer of your choice. The built-in `o200k_base` counter is the cargo feature `o200k`, on by default; it adds a 32 MB dictionary to the program, and a library user who brings their own counter can turn it off with `default-features = false`. `unpack_with_limit` sets the size limit of the restored text.

### The format

```text
[steno:3 § sum=1a2b3c4d] Each §N below stands for the text listed after §N= here.
§1=/home/user/steno
§2=src/pack

§1/§2/mod.rs
```

- Line 1 is the header: format version 3, the marker character, an optional checksum, then a note the decoder ignores.
- The legend follows, one alias per line, with numbers that increase from line to line, normally from 1. A value never contains a line break.
- One empty line ends the legend. The rest is the body, with one line per line of the original.
- The marker is chosen for each input: a character that occurs nowhere in the original, so the body needs no escaping.
- If the original continues with a digit, a `;` or an `=` right after an alias, the encoder writes a `;` after the number and the decoder drops it.
- `[steno:3 raw]` is a header with no legend and an untouched body. `pack` writes it only for input that itself begins with a steno header, so that such text can still be restored. It is the one case where the output is larger than the input: by 7 tokens, or 15 with a checksum.

## The older dictionary mode

Before `pack`, steno replaced common English phrases with short codes from a fixed dictionary. That mode is still here as `compress` and `decompress`, and it restores exactly, but measured in tokens it makes text slightly larger. It is frozen: no new work goes into it.

Core dictionary only, on the nine texts in [`bench/corpus`](bench/corpus):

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

With the three packs in [`dictionaries/community`](dictionaries/community) installed, the total is 4,966 to 5,050 tokens (+1.7%). A tokenizer already stores a common phrase such as "in order to" in very few tokens, and an unusual code can take more tokens than the word it replaces.

```bash
deemuk compress notes.md > notes.steno     # or: cat notes.md | deemuk compress
deemuk decompress notes.steno              # prints the exact original
deemuk stats notes.md                      # sizes before and after, in bytes
deemuk dict list                           # installed dictionary packs
```

A pack is a TOML file with a `[meta]` block and an `[entries]` table of `"phrase" = "code"`. See [`docs/contributing-dictionaries.md`](docs/contributing-dictionaries.md). Packs and statistics live in your config folder; set `STENO_CONFIG_DIR` to use another one. `deemuk learn` and `deemuk suggest` propose personal dictionary entries and are unfinished.

`deemuk serve` starts an MCP server with `steno_compress`, `steno_decompress` and `steno_stats`. These tools take text the model has already read, so they cannot save context.

## Known limitations

- **The saving depends on the input.** Text without long repeats comes back unchanged.
- **`pack` works line by line.** A repeat that spans a line break is not found, and an alias value is at most 400 bytes.
- **Inputs over 1 MiB are returned unchanged.**
- **The work is capped, not the time.** `pack` stops searching after a fixed amount of work, so the same input gives the same output on any machine. Typical tool output of a few hundred kilobytes takes well under a second. A text near 1 MiB takes about a second, and a few seconds if it is mostly long runs of one character such as `-----`, which the tokenizer is slow on. Very long single lines, such as minified JSON, are searched less deeply.
- **A model may answer in the short form.** In the reading test a small model wrote `§6:48:…` instead of the full line in 32 of 174 answers. The hook stops a tool call with an alias in it and tells the model what the alias stands for, but nothing does that for what a model says to you.
- **Windows PowerShell 5.1** re-encodes piped text, which damages the marker character. Use files (`deemuk pack in.txt > out.txt` from `cmd`, or PowerShell 7).
- **UTF-8 text only.** Binary files are refused.
- **The dictionary mode** has limits of its own: restoring needs the same dictionaries that were installed when the text was compressed, there is no integrity check, and text compressed by 1.x has to be decompressed by the version that wrote it.

## What comes next

1. **A wider reading test.** More models, and tasks of several steps instead of single lookups.
2. **Hooks for more coding assistants,** and tool results that are not plain text, such as Claude Code's file lists.
3. **A larger public set of real tool outputs,** so that other tools can be measured on the same texts.

## Contributing

Bug reports and measurements are the most useful contributions right now: run `bench/tokens.py` on your own text and open an issue with the table. See [`CONTRIBUTING.md`](CONTRIBUTING.md), and [`bench/README.md`](bench/README.md) for the rules numbers in this project must follow.

## License

MIT. See [`LICENSE`](LICENSE).
