// The o200k_base token counter for the page, from the gpt-tokenizer package.
// Text is counted as plain text: "<|endoftext|>" in a paste is just characters.
import { encode } from 'gpt-tokenizer/encoding/o200k_base'

export function countTokens(text) {
  return encode(text, { disallowedSpecial: new Set() }).length
}
