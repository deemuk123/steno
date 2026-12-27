#!/usr/bin/env python3
"""Does a model read packed text as well as the original?

    cargo build --release
    python3 bench/reading.py questions                 # show what would be asked
    python3 bench/reading.py run --runner "CMD"        # ask a model, print a table
    python3 bench/reading.py run --runner "CMD" my-output.txt

For every text that `deemuk pack` makes smaller, the script writes a few
questions whose answers can be checked by a program: give the whole line that
contains some word, give the line after a given line, count the lines that contain a
word. It then asks a model the same questions twice, once with the original
text in front of it and once with the packed text, and compares.

The prompt is the same both times except for the text. Nothing in it explains
the packed form; the header line that `pack` writes is all the model gets,
because that is all it gets in real use.

CMD is any command that reads a prompt on standard input and prints the
model's reply, so the script is not tied to one provider. It is run once per
text and form. The questions come from the text by fixed rules, with no
random choices, so two people asking the same model ask the same thing.

An answer counts as right only if it is the line as it reads in the original,
character for character apart from white space at the ends. Three numbers are
reported for the packed form:

    right          the answer matches the original
    right if the aliases are written out
                   the model found the right line but left an alias in it
    alias left in  the answer contains a marker character at all
"""

import argparse
import json
import os
import pathlib
import re
import shlex
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXE = "deemuk.exe" if os.name == "nt" else "deemuk"
HEADER = "[steno:3 "
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_.-]{5,}")
# Checksums and other long hexadecimal strings make poor things to ask about.
HEX = re.compile(r"[0-9a-fA-F]{12,}")
# Questions per text at --depth 1: lines an alias changed, lines it left
# alone, counts.
CHANGED, SAME, COUNTS = 4, 2, 1


def pack(binary, text):
    done = subprocess.run(
        [str(binary), "pack", "--no-checksum"], input=text.encode(), capture_output=True
    )
    if done.returncode != 0:
        sys.exit(f"pack failed: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout.decode()


def split_packed(packed):
    """The marker, the legend as {number: value}, and the body lines."""
    header, rest = packed.split("\n", 1)
    marker = header[len(HEADER)]
    legend = {}
    while True:
        line, rest = rest.split("\n", 1)
        if not line:
            break
        number, value = line[len(marker):].split("=", 1)
        legend[int(number)] = value
    return marker, legend, rest.split("\n")


def write_out(answer, marker, legend):
    """The answer with every alias replaced by its legend value."""
    reference = re.escape(marker) + r"([1-9][0-9]*)(?:;(?=[0-9;=]))?"
    return re.sub(reference, lambda m: legend.get(int(m.group(1)), m.group(0)), answer)


def spread(items, wanted):
    """`wanted` items taken at even steps, the same ones on every run."""
    if len(items) <= wanted:
        return list(items)
    step = len(items) / wanted
    return [items[int(i * step + step / 2)] for i in range(wanted)]


def questions_for(text, body, depth=1):
    """Questions about `text`, as dicts with kind, anchor, line and answer."""
    lines = text.split("\n")
    stripped = [line.strip() for line in lines]
    counts = {}
    for line in lines:
        for word in set(WORD.findall(line)):
            counts[word] = counts.get(word, 0) + 1
    once_in_text = {
        w for w in counts
        if counts[w] == 1 and text.count(w) == 1 and len(w) <= 40 and not HEX.fullmatch(w)
    }
    lines_seen = {}
    for line in stripped:
        lines_seen[line] = lines_seen.get(line, 0) + 1

    def word_of(at):
        found = [w for w in WORD.findall(lines[at]) if w in once_in_text]
        return max(found, key=len) if found else None

    def anchor_of(at):
        """Something that points at line `at` and nothing else: a word, or the whole line."""
        if at < 0 or not stripped[at]:
            return None
        if word_of(at):
            return ("word", word_of(at))
        if lines_seen[stripped[at]] == 1 and len(stripped[at]) >= 8:
            return ("line", stripped[at])
        return None

    def askable(at):
        return bool(stripped[at]) and (word_of(at) is not None or anchor_of(at - 1) is not None)

    changed = [at for at in range(len(lines)) if askable(at) and body[at] != lines[at]]
    same = [at for at in range(len(lines)) if askable(at) and body[at] == lines[at]]

    asked = []
    for turn, at in enumerate(spread(changed, CHANGED * depth) + spread(same, SAME * depth)):
        before = anchor_of(at - 1)
        if before and (turn % 2 == 1 or word_of(at) is None):
            asked.append(dict(kind="next", anchor=before, line=at, answer=stripped[at]))
        else:
            asked.append(dict(kind="line", anchor=("word", word_of(at)), line=at, answer=stripped[at]))

    # A word that stands on a handful of lines, to be counted.
    few = sorted(w for w, n in counts.items() if 3 <= n <= 9 and text.count(w) == n and not HEX.fullmatch(w))
    for word in spread(few, COUNTS * depth):
        asked.append(dict(kind="count", anchor=("word", word), line=None, answer=str(counts[word])))
    return asked


def wording(question):
    kind, (how, anchor) = question["kind"], question["anchor"]
    if kind == "count":
        return f"How many lines contain `{anchor}`? Reply with a number."
    if kind == "line":
        return f"Which line contains `{anchor}`? Reply with the whole line."
    which = f"the line that contains `{anchor}`" if how == "word" else f"the line `{anchor}`"
    return f"Which line comes right after {which}? Reply with the whole line."


def prompt_for(text, asked):
    numbered = "\n".join(f"{n}. {wording(q)}" for n, q in enumerate(asked, 1))
    return (
        "Here is the output of a command, between the two lines of dashes.\n"
        "----------\n"
        f"{text}\n"
        "----------\n"
        "Answer these questions about it.\n"
        f"{numbered}\n"
        f"Reply with exactly {len(asked)} lines of the form `1: answer` and nothing else.\n"
    )


def ask(runner, prompt):
    done = subprocess.run(shlex.split(runner), input=prompt, capture_output=True, text=True, timeout=900)
    if done.returncode != 0:
        sys.exit(f"the runner failed: {done.stderr.strip()[:500]}")
    answers = {}
    for line in done.stdout.split("\n"):
        match = re.match(r"\s*(\d+)\s*[:.)]\s?(.*)$", line)
        if match:
            answers.setdefault(int(match.group(1)), match.group(2))
    return answers


def clean(answer):
    answer = answer.strip()
    if len(answer) >= 2 and answer[0] == answer[-1] == "`":
        answer = answer[1:-1].strip()
    return answer


def right(question, answer):
    if question["kind"] == "count":
        found = re.search(r"\d+", answer)
        return bool(found) and found.group(0) == question["answer"]
    return clean(answer) == question["answer"]


def load(binary, paths, depth):
    """Every text that packs, with its packed form and its questions."""
    out = []
    for path in paths:
        text = path.read_text(encoding="utf-8")
        packed = pack(binary, text)
        if not packed.startswith(HEADER) or packed.startswith(HEADER + "raw"):
            continue
        marker, legend, body = split_packed(packed)
        asked = questions_for(text, body, depth)
        if asked:
            out.append(dict(path=path, text=text, packed=packed, marker=marker, legend=legend, asked=asked))
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("command", choices=["questions", "run"])
    parser.add_argument("files", nargs="*", type=pathlib.Path)
    parser.add_argument("--runner", help="command that reads a prompt on stdin and prints the reply")
    parser.add_argument("--binary", type=pathlib.Path, default=ROOT / "target" / "release" / EXE)
    parser.add_argument("--out", type=pathlib.Path, help="write every question and answer here as JSON")
    parser.add_argument("--depth", type=int, default=1, help="ask this many times the usual 7 questions per text")
    args = parser.parse_args()

    if not args.binary.is_file():
        sys.exit(f"{args.binary} not found. Run: cargo build --release")
    paths = [p.resolve() for p in args.files] or sorted(
        p for p in (ROOT / "bench" / "corpus" / "tool-output").iterdir() if p.is_file()
    )
    texts = load(args.binary, paths, max(1, args.depth))
    if not texts:
        sys.exit("None of these texts gets smaller when packed, so there is nothing to compare.")

    if args.command == "questions":
        for item in texts:
            print(f"## {item['path'].name}")
            for n, question in enumerate(item["asked"], 1):
                print(f"{n}. {wording(question)}\n   -> {question['answer']}")
            print()
        return

    if not args.runner:
        sys.exit("run needs --runner \"command that reads a prompt on stdin\"")

    record = []
    print("| File | Questions | Right on the original | Right on the packed form | Right if the aliases are written out | Alias left in |")
    print("|---|---:|---:|---:|---:|---:|")
    totals = [0, 0, 0, 0, 0]
    for item in texts:
        asked = item["asked"]
        plain = ask(args.runner, prompt_for(item["text"], asked))
        packed = ask(args.runner, prompt_for(item["packed"], asked))
        row = [len(asked), 0, 0, 0, 0]
        for n, question in enumerate(asked, 1):
            on_plain, on_packed = plain.get(n, ""), packed.get(n, "")
            written_out = write_out(on_packed, item["marker"], item["legend"])
            leak = item["marker"] in on_packed
            row[1] += right(question, on_plain)
            row[2] += right(question, on_packed)
            row[3] += right(question, written_out)
            row[4] += leak
            record.append(dict(
                file=item["path"].name, question=wording(question), expected=question["answer"],
                on_original=on_plain, on_packed=on_packed,
                right_on_original=right(question, on_plain), right_on_packed=right(question, on_packed),
                right_if_written_out=right(question, written_out), alias_left_in=leak,
            ))
        totals = [a + b for a, b in zip(totals, row)]
        print(f"| `{item['path'].name}` | " + " | ".join(str(n) for n in row) + " |", flush=True)
    print("| **Total** | " + " | ".join(f"**{n}**" for n in totals) + " |")

    if args.out:
        args.out.write_text(json.dumps(record, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    try:
        main()
    except BrokenPipeError:
        # The reader went away (`| head`); there is nothing left to say.
        sys.stderr.close()
