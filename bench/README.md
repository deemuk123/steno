# Benchmark

`tokens.py` measures what steno does to a fixed set of small texts, in bytes and in LLM tokens, and checks that every file is restored exactly.

```bash
pip install tiktoken
cargo build --release
python3 bench/tokens.py                 # the built-in set
python3 bench/tokens.py my-notes.md     # your own files
```

Tokens are counted with OpenAI's public `o200k_base` tokenizer (`--encoding cl100k_base` for the older one). Other models split text differently, so treat the numbers as a guide.

## The texts

The files in `corpus/` were written for this benchmark, so they can be shared freely. They are short samples of the kinds of text people paste into an LLM: an abstract, assistant-style prose, a chat log, a clinical note, a Python file, meeting notes, a README, a stack trace and a technical explainer.

They are a starting point, not a verdict. If you have text where steno does better or worse, run the script on it and open an issue with the table.

## Rules for numbers in this project

- Report tokens, and name the tokenizer. Bytes alone say little about LLM cost.
- Include the header and anything else the output needs.
- Show the cases that get worse next to the ones that get better.
- Every number in the README must come from a command a reader can run.
