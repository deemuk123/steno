//! steno's pack engine for the browser.
//!
//! The engine itself is not copied: `src/pack` of the main crate is compiled
//! in as it is. What this file adds is the thin layer a web page needs:
//! memory to put text into, and `pack` / `unpack` calls that answer in JSON.
//!
//! Tokens are counted by the page (`count_tokens`, a function the page hands
//! in when it loads the module), because the tokenizer the command-line
//! program carries is far too large to send to a browser.

#[path = "../../../src/pack/mod.rs"]
#[allow(dead_code)]
pub mod pack;

use pack::{PackOptions, Skipped, TokenCounter};
use serde_json::json;

#[link(wasm_import_module = "env")]
extern "C" {
    /// Number of tokens in the UTF-8 text at `ptr`, counted by the page.
    fn count_tokens(ptr: *const u8, len: usize) -> u32;
}

struct PageCounter;

impl TokenCounter for PageCounter {
    fn count(&self, text: &str) -> usize {
        // SAFETY: the page reads `len` bytes at `ptr` and keeps nothing.
        unsafe { count_tokens(text.as_ptr(), text.len()) as usize }
    }

    fn name(&self) -> &str {
        "o200k_base"
    }
}

/// The answer to the last call, kept until the page has read it.
static mut ANSWER: Vec<u8> = Vec::new();

fn answer(value: serde_json::Value) -> usize {
    let bytes = value.to_string().into_bytes();
    let len = bytes.len();
    // SAFETY: a page runs this module on one thread.
    unsafe { ANSWER = bytes };
    len
}

/// Room for `len` bytes of input. Give it back with [`steno_free`].
#[no_mangle]
pub extern "C" fn steno_alloc(len: usize) -> *mut u8 {
    let mut room = Vec::<u8>::with_capacity(len.max(1));
    let ptr = room.as_mut_ptr();
    std::mem::forget(room);
    ptr
}

/// # Safety
/// `ptr` and `len` must come from one call of [`steno_alloc`].
#[no_mangle]
pub unsafe extern "C" fn steno_free(ptr: *mut u8, len: usize) {
    drop(Vec::from_raw_parts(ptr, 0, len.max(1)));
}

/// Where the last answer is. Its length is what the call returned.
#[no_mangle]
pub extern "C" fn steno_answer() -> *const u8 {
    // SAFETY: see `answer`.
    unsafe { (*std::ptr::addr_of!(ANSWER)).as_ptr() }
}

unsafe fn text_at<'a>(ptr: *const u8, len: usize) -> Result<&'a str, usize> {
    std::str::from_utf8(std::slice::from_raw_parts(ptr, len))
        .map_err(|_| answer(json!({"error": "the text is not valid UTF-8"})))
}

/// Packs the text at `ptr`, with the options the command-line program uses.
/// Returns the length of the JSON answer.
///
/// # Safety
/// `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn steno_pack(ptr: *const u8, len: usize, checksum: u32) -> usize {
    let input = match text_at(ptr, len) {
        Ok(text) => text,
        Err(len) => return len,
    };
    let mut options = PackOptions::default();
    options.checksum = checksum != 0;
    let packed = pack::pack_with(input, &options, &PageCounter);
    let why = packed.skipped.map(|skipped| match skipped {
        Skipped::TooSmall => "The text is too short for packing to pay.",
        Skipped::TooLarge => "The text is over 1 MiB, which is more than pack takes.",
        Skipped::NoFreeMarker => "The text already uses every character an alias could be marked with.",
        Skipped::NothingToAlias => "Nothing in the text repeats often enough to be worth an alias.",
        Skipped::NotSmallerEnough => "Packed, it would not be at least 5% and 16 tokens smaller, so it stays as it is.",
        Skipped::SelfCheckFailed => "The packed form did not restore to the original, so it was thrown away. Please report this text.",
        #[allow(unreachable_patterns)]
        _ => "The text was left as it is.",
    });
    let before = packed
        .tokens
        .map_or_else(|| PageCounter.count(input), |t| t.before);
    let after = packed.tokens.map_or(before, |t| t.after);
    let aliases: Vec<_> = packed
        .aliases
        .iter()
        .map(|a| json!({"number": a.number, "value": a.value, "uses": a.uses}))
        .collect();
    answer(json!({
        "text": packed.text,
        "changed": packed.changed,
        "why": why,
        "tokensBefore": before,
        "tokensAfter": after,
        "aliases": aliases,
    }))
}

/// Restores packed text. Returns the length of the JSON answer.
///
/// # Safety
/// `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn steno_unpack(ptr: *const u8, len: usize) -> usize {
    let input = match text_at(ptr, len) {
        Ok(text) => text,
        Err(len) => return len,
    };
    match pack::unpack(input) {
        Ok(text) => answer(json!({"text": text, "hadHeader": input.trim_start_matches('\u{feff}').starts_with(pack::MAGIC)})),
        Err(e) => answer(json!({"error": e.to_string()})),
    }
}
