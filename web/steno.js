// Loads steno's pack engine (WebAssembly) and gives it a token counter.
// Used by the page and by test.mjs, so both run exactly the same code.

const decoder = new TextDecoder('utf-8', { fatal: true })
const encoder = new TextEncoder()

/**
 * @param {BufferSource} wasmBytes  the compiled engine (steno.wasm)
 * @param {(text: string) => number} countTokens  an o200k_base token counter
 */
export async function loadSteno(wasmBytes, countTokens) {
  let memory
  const { instance } = await WebAssembly.instantiate(wasmBytes, {
    env: {
      count_tokens: (ptr, len) =>
        countTokens(decoder.decode(new Uint8Array(memory.buffer, ptr, len))),
    },
  })
  const engine = instance.exports
  memory = engine.memory

  function call(run, text) {
    const bytes = encoder.encode(text)
    const ptr = engine.steno_alloc(bytes.length)
    try {
      new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes)
      const length = run(ptr, bytes.length)
      // The engine may have grown its memory, so look at the buffer afresh.
      const answer = new Uint8Array(memory.buffer, engine.steno_answer(), length)
      return JSON.parse(decoder.decode(answer))
    } finally {
      engine.steno_free(ptr, bytes.length)
    }
  }

  return {
    /** Packs text the way `deemuk pack` does. */
    pack: (text, { checksum = true } = {}) =>
      call((ptr, len) => engine.steno_pack(ptr, len, checksum ? 1 : 0), text),
    /** Restores packed text the way `deemuk unpack` does. */
    unpack: (text) => call((ptr, len) => engine.steno_unpack(ptr, len), text),
    countTokens,
  }
}
