#!/usr/bin/env python3
"""Measure what steno does to a set of texts, in bytes and in LLM tokens.

    pip install tiktoken
    cargo build --release
    python3 bench/tokens.py                      # the built-in texts
    python3 bench/tokens.py notes.md             # your own files
    python3 bench/tokens.py --pack my.toml notes.md   # with your own pack

Two things are measured. `pack` gives repeated text a per-input alias and
keeps the result only if it has fewer tokens. `compress` is the older fixed
phrase dictionary.

Tokens are counted with OpenAI's public o200k_base tokenizer. Other models
split text differently, so treat the numbers as a guide, not a bill.

Every file is compressed and then decompressed, and the script stops if the
result is not byte-for-byte the original. It runs in a temporary config
folder (through STENO_CONFIG_DIR), so the packs you have installed do not
change the result and nothing is added to your own setup.
"""

import argparse
import os
import pathlib
import subprocess
import sys
import tempfile

try:
    import tiktoken
except ImportError:
    sys.exit("This script needs tiktoken: pip install tiktoken")

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXE = "deemuk.exe" if os.name == "nt" else "deemuk"
PACKS = sorted((ROOT / "dictionaries" / "community").glob("*.toml"))


def run(binary, env, args, data=None, what=""):
    done = subprocess.run([str(binary), *args], input=data, capture_output=True, env=env)
    if done.returncode != 0:
        where = f" on {what}" if what else ""
        sys.exit(f"{' '.join(args)} failed{where}: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout


def clean_env(folder):
    """An environment in which the binary uses an empty config folder."""
    env = dict(os.environ)
    env["STENO_CONFIG_DIR"] = folder
    return env


def measure(binary, env, files, count, there=("compress",), back=("decompress",)):
    rows = []
    for path in files:
        original = path.read_bytes()
        packed = run(binary, env, list(there), original, what=path)
        if run(binary, env, list(back), packed, what=path) != original:
            sys.exit(f"{path}: {back[0]} did not return the original text")
        rows.append((len(original), len(packed), count(original), count(packed)))
    return rows


def texts_in(folder):
    return sorted(p for p in folder.iterdir() if p.is_file() and not p.name.startswith("."))


def change(before, after):
    return f"{(after - before) / before * 100:+.1f}%" if before else "n/a"


def table(title, files, rows):
    print(f"\n### {title}\n")
    print("| File | Bytes | After | Change | Tokens | After | Change |")
    print("|---|---:|---:|---:|---:|---:|---:|")
    for path, (b0, b1, t0, t1) in zip(files, rows):
        name = path.name
        print(f"| `{name}` | {b0:,} | {b1:,} | {change(b0, b1)} | {t0:,} | {t1:,} | {change(t0, t1)} |")
    b0, b1, t0, t1 = (sum(r[i] for r in rows) for i in range(4))
    print(f"| **Total** | {b0:,} | {b1:,} | {change(b0, b1)} | {t0:,} | {t1:,} | {change(t0, t1)} |")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--binary", default=ROOT / "target" / "release" / EXE, type=pathlib.Path)
    parser.add_argument("--encoding", default="o200k_base", help="tiktoken encoding name")
    parser.add_argument(
        "--pack",
        action="append",
        type=pathlib.Path,
        default=[],
        help="measure with this pack instead of the bundled ones (repeatable)",
    )
    parser.add_argument("files", nargs="*", type=pathlib.Path, help="files to measure instead of the built-in set")
    args = parser.parse_args()

    binary = args.binary.resolve()
    if not binary.is_file():
        sys.exit(f"{args.binary} not found. Run: cargo build --release")
    try:
        encoding = tiktoken.get_encoding(args.encoding)
    except ValueError as error:
        sys.exit(str(error))

    def count(data):
        return len(encoding.encode(data.decode("utf-8"), disallowed_special=()))

    corpus = ROOT / "bench" / "corpus"
    given = [p.resolve() for p in args.files]
    prose = given or texts_in(corpus)
    tool_output = [] if given else texts_in(corpus / "tool-output")
    for path in [*prose, *args.pack]:
        if not path.is_file():
            sys.exit(f"{path} is not a file")
    packs = [p.resolve() for p in args.pack] or PACKS

    version = run(binary, dict(os.environ), ["--version"]).decode().strip()
    print(f"{version}, tokens counted with {args.encoding}")

    with tempfile.TemporaryDirectory() as folder:
        env = clean_env(folder)
        help_text = run(binary, env, ["--help"]).decode(errors="replace")
        if "STENO_CONFIG_DIR" not in help_text:
            sys.exit("This binary is too old to be measured safely: it ignores STENO_CONFIG_DIR.")

        if "unpack" in help_text:
            pack = dict(there=("pack", "--no-checksum"), back=("unpack",))
            if tool_output:
                table("pack: tool output", tool_output, measure(binary, env, tool_output, count, **pack))
            table("pack: prose and code" if not given else "pack", prose, measure(binary, env, prose, count, **pack))

        table("compress: core dictionary only", prose, measure(binary, env, prose, count))
        for pack_file in packs:
            run(binary, env, ["dict", "add", str(pack_file)], what=pack_file)
        names = ", ".join(p.stem for p in packs)
        table(f"compress: core dictionary plus packs ({names})", prose, measure(binary, env, prose, count))


if __name__ == "__main__":
    main()
