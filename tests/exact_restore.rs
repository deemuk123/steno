//! `decompress(compress(text))` must return `text` byte for byte, for any input.

use std::path::Path;
use steno::dictionary::{load_core, load_from_dir};
use steno::{Codec, DictionarySet, StenoError};

fn core_only() -> Codec {
    Codec::new(load_core(), DictionarySet::new())
}

fn all_packs() -> Codec {
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("dictionaries/community");
    let domain = load_from_dir(&packs);
    assert!(domain.entries.len() > 100, "community packs did not load");
    Codec::new(load_core(), domain)
}

fn custom(entries: &[(&str, &str)]) -> Codec {
    let mut domain = DictionarySet::new();
    for (phrase, code) in entries {
        domain.entries.insert(phrase.to_string(), code.to_string());
        domain.reverse.insert(code.to_string(), phrase.to_string());
    }
    Codec::new(DictionarySet::new(), domain)
}

fn assert_exact(codec: &Codec, text: &str) {
    let compressed = codec.compress(text).unwrap().text;
    let restored = codec.decompress(&compressed).unwrap();
    assert_eq!(restored, text, "compressed form was: {compressed:?}");
}

#[test]
fn keeps_capital_letters() {
    for text in [
        "In order to win",
        "IN ORDER TO win",
        "In Order To win",
        "in order to win",
    ] {
        assert_exact(&core_only(), text);
    }
}

#[test]
fn keeps_whitespace() {
    for text in [
        "",
        "\n",
        "a  \n\n\n\nb\n",
        "\n\n  in order to  \n",
        "in order to\r\nwin\r\n",
        "\tin order to\t",
    ] {
        assert_exact(&core_only(), text);
    }
}

#[test]
fn does_not_expand_codes_inside_words() {
    assert_exact(
        &all_packs(),
        "The Total was 5 T and the BP rose. We retry into significant returns.",
    );
}

#[test]
fn keeps_text_that_already_looks_like_codes_or_marks() {
    for text in [
        "The arrow → stays",
        "→",
        "~→ ^→ ~^→ ~~→ ^^→",
        "~ ^ ~x ^x",
        "e.g. this, e.g. that",
        "→.",
    ] {
        assert_exact(&core_only(), text);
        assert_exact(&all_packs(), text);
    }
}

#[test]
fn survives_awkward_custom_dictionaries() {
    let codec = custom(&[
        ("alpha beta", "e"),
        ("gamma delta", "e.g."),
        ("two words", "a b"),
        ("same code one", "x"),
        ("same code two", "x"),
        ("marked phrase", "~m"),
        ("Already Capital", "AC"),
        ("élan vital force", "év"),
        ("empty code", ""),
        ("", "blank"),
    ]);
    for text in [
        "alpha beta.g. then gamma delta",
        "two words a b",
        "same code one same code two x",
        "marked phrase ~m m",
        "Already Capital already capital AC ^AC",
        "élan vital force Élan vital force év",
        "empty code blank",
    ] {
        assert_exact(&codec, text);
    }
}

#[test]
fn restores_this_repository() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        "README.md",
        "CHANGELOG.md",
        "src/main.rs",
        "src/layers/substitute.rs",
        "docs/contributing-dictionaries.md",
        "bench/corpus/ai_prose.txt",
        "bench/corpus/chat.txt",
        "bench/corpus/clinical.txt",
        "bench/corpus/code.py",
        "bench/corpus/stacktrace.txt",
        "dictionaries/core/universal.toml",
        "dictionaries/community/steno-dict-medical.toml",
    ];
    for codec in [core_only(), all_packs()] {
        for file in files {
            assert_exact(&codec, &std::fs::read_to_string(root.join(file)).unwrap());
        }
    }
}

/// Random mixes of phrases, codes, marks and separators, with a fixed seed.
#[test]
fn restores_random_text() {
    let codec = all_packs();
    let mut pieces: Vec<String> = Vec::new();
    for dict in [&codec.core_dict, &codec.domain_dict] {
        for (phrase, code) in &dict.entries {
            pieces.push(phrase.clone());
            pieces.push(code.clone());
            pieces.push(phrase[..1].to_uppercase() + &phrase[1..]);
        }
    }
    pieces.sort();
    let glue = [
        " ", " ", " ", "", "\n", "\r\n", "\t", "  ", ".", ",", ":", ". ", "~", "^", "~^", "é",
        " x ",
    ];

    let mut state = 0x5EED_u64;
    let mut pick = |n: usize| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize % n
    };
    for _ in 0..3000 {
        let mut text = String::new();
        for _ in 0..8 {
            text.push_str(&pieces[pick(pieces.len())]);
            text.push_str(glue[pick(glue.len())]);
        }
        assert_exact(&codec, &text);
    }
}

#[test]
fn old_format_is_refused_with_a_clear_error() {
    let old = "[steno:v1:dict=a754488e]\n→ win";
    let error = core_only().decompress(old).unwrap_err();
    assert!(error.to_string().contains("1.1.0"), "{error}");
    assert!(matches!(
        core_only().compress(old),
        Err(StenoError::AlreadyCompressed)
    ));
}
