# The try-it page

A static page that runs steno's `pack` in the browser. Nothing a visitor pastes leaves their machine.

- `engine/` compiles the source files of `src/pack` to WebAssembly as they are. Nothing of the engine is copied or rewritten for the page.
- `tokenizer-entry.js` is the o200k_base token counter, from the [gpt-tokenizer](https://www.npmjs.com/package/gpt-tokenizer) package (MIT). The command-line program carries its own tokenizer, which is far too large for a page, so the page counts in JavaScript and hands the counter to the engine.
- `steno.js` loads the engine. `app.js` and `index.html` are the page.
- `test.mjs` checks that the page's engine gives byte for byte what `deemuk pack` gives, on every text of `bench/corpus` and a few awkward ones.

## Build and check

```bash
rustup target add wasm32-unknown-unknown
cargo build --release          # the command-line program, for the comparison
npm ci --prefix web
sh web/build.sh                # writes web/dist
node web/test.mjs
python3 -m http.server --directory web/dist 8000   # then open http://localhost:8000
```

`web/dist` is what gets published. It is built by `.github/workflows/pages.yml` on every push to `main` and is not kept in the repository.
