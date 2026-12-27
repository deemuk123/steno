//! The promises of `steno::pack`, checked on fixed and on generated inputs:
//! exact restore, never more tokens than the input, same output every time.
#![cfg(feature = "o200k")]

use std::path::Path;
use steno::pack::{
    pack, pack_with, unpack, O200k, PackOptions, Skipped, TokenCounter, UnpackError, MAGIC, MARKERS,
};

fn options() -> PackOptions {
    PackOptions::default()
}

/// The default options with one or more fields changed.
fn with(change: impl FnOnce(&mut PackOptions)) -> PackOptions {
    let mut options = options();
    change(&mut options);
    options
}

/// Packs, checks every promise, and returns the result.
fn check(input: &str, options: &PackOptions) -> steno::pack::Packed {
    let packed = pack(input, options);

    let restored = unpack(&packed.text)
        .unwrap_or_else(|e| panic!("unpack failed: {e}\npacked: {:?}", packed.text));
    assert_eq!(
        restored, input,
        "restore is not exact; packed form was {:?}",
        packed.text
    );

    if let Some(tokens) = packed.tokens {
        assert_eq!(tokens.before, O200k.count(input));
        assert_eq!(tokens.after, O200k.count(&packed.text));
    }
    assert_eq!(packed.changed, packed.text != input);
    if packed.skipped.is_none() {
        let tokens = packed
            .tokens
            .expect("a packed result always carries its counts");
        let needed = options
            .min_saving_tokens
            .max((tokens.before * options.min_saving_permille).div_ceil(1000));
        assert!(
            tokens.after + needed <= tokens.before,
            "kept a packed form that saves too little: {} -> {}",
            tokens.before,
            tokens.after
        );
        assert!(packed.changed);
        assert!(!packed.aliases.is_empty());
    } else {
        assert!(packed.aliases.is_empty());
        // Left alone, or wrapped because the text itself begins with a header.
        let headed = input.strip_prefix('\u{feff}').unwrap_or(input);
        assert_eq!(packed.changed, headed.starts_with(MAGIC));
        if !packed.changed {
            assert_eq!(packed.text, input);
        }
    }

    let again = pack(input, options);
    assert_eq!(
        again.text, packed.text,
        "packing the same input twice gave different output"
    );
    packed
}

fn path_listing(count: usize) -> String {
    (0..count)
        .map(|i| format!("/home/user/project/src/components/widgets/file_{i}.tsx\n"))
        .collect()
}

#[test]
fn packs_a_path_listing_and_restores_it() {
    let input = path_listing(60);
    let packed = check(&input, &options());
    assert!(packed.changed);
    let tokens = packed.tokens.unwrap();
    assert!(
        tokens.after * 10 < tokens.before * 8,
        "{} -> {}",
        tokens.before,
        tokens.after
    );
    assert_eq!(
        packed.aliases[0].value,
        "/home/user/project/src/components/widgets"
    );
    assert_eq!(packed.aliases[0].uses, 60);
    assert!(packed
        .text
        .starts_with("[steno:3 §] Each §N below stands for the text listed after §N= here.\n§1="));
}

#[test]
fn the_body_has_one_line_per_input_line() {
    let input = path_listing(40);
    let packed = check(&input, &options());
    let body = packed.text.split_once("\n\n").unwrap().1;
    assert_eq!(body.lines().count(), input.lines().count());
    for (packed_line, original) in body.lines().zip(input.lines()) {
        assert_eq!(
            packed_line,
            original.replace("/home/user/project/src/components/widgets", "§1")
        );
    }
}

#[test]
fn leaves_text_alone_when_packing_would_not_pay() {
    for input in [
        "",
        "\n",
        "short",
        "The quick brown fox jumps over the lazy dog. Nothing here repeats, so there is nothing to alias, \
         and the packer must hand the text back exactly as it came in, without a header or anything else. \
         That is the whole point of the never worse rule, which this sentence is here to exercise at length.",
    ] {
        let packed = check(input, &options());
        assert!(!packed.changed, "{input:?}");
        assert_eq!(packed.text, input);
    }
    assert_eq!(check("tiny", &options()).skipped, Some(Skipped::TooSmall));
}

#[test]
fn a_few_repeats_that_cannot_pay_for_the_header_are_left_alone() {
    // Three uses of a short prefix save less than the header costs.
    let input = format!(
        "{}\nsrc/pack/mod.rs\nsrc/pack/format.rs\nsrc/pack/mine.rs\n",
        "unrelated words fill this line so that the input is long enough to be considered at all. "
            .repeat(3)
    );
    let packed = check(&input, &options());
    assert!(!packed.changed);
}

#[test]
fn respects_size_limits_and_alias_cap() {
    let input = path_listing(60);
    let small = with(|o| o.min_input_bytes = input.len() + 1);
    assert_eq!(check(&input, &small).skipped, Some(Skipped::TooSmall));
    let large = with(|o| o.max_input_bytes = input.len() - 1);
    assert_eq!(check(&input, &large).skipped, Some(Skipped::TooLarge));

    let mut mixed = String::new();
    for dir in [
        "alpha/one/two/three",
        "beta/four/five/six",
        "gamma/seven/eight/nine",
    ] {
        for i in 0..30 {
            mixed.push_str(&format!("/srv/{dir}/item_{i}.json\n"));
        }
    }
    let capped = with(|o| o.max_aliases = 1);
    assert_eq!(check(&mixed, &capped).aliases.len(), 1);
    assert!(check(&mixed, &options()).aliases.len() >= 3);
}

#[test]
fn works_without_a_trailing_newline_and_with_windows_line_endings() {
    let unix = path_listing(40);
    check(unix.trim_end_matches('\n'), &options());
    let windows = unix.replace('\n', "\r\n");
    let packed = check(&windows, &options());
    assert!(packed.changed);
    assert!(packed.aliases.iter().all(|a| !a.value.contains('\r')));
}

#[test]
fn works_with_text_outside_ascii() {
    let input: String = (0..50)
        .map(|i| format!("/données/projets/résumé/文档/αβγ/fichier_{i}.txt → prêt\n"))
        .collect();
    let packed = check(&input, &options());
    assert!(packed.changed);
}

#[test]
fn picks_a_marker_the_text_does_not_use() {
    let input = format!("§ 12 of the contract, see also ¶ 3.\n{}", path_listing(50));
    let packed = check(&input, &options());
    assert!(packed.changed);
    assert!(
        packed.text.starts_with("[steno:3 ¿]"),
        "{}",
        &packed.text[..40]
    );
}

#[test]
fn gives_up_when_every_marker_is_taken() {
    let all: String = MARKERS.iter().collect();
    let input = format!("{all}\n{}", path_listing(50));
    let packed = check(&input, &options());
    assert_eq!(packed.skipped, Some(Skipped::NoFreeMarker));
    assert_eq!(packed.text, input);
}

#[test]
fn text_that_begins_with_a_steno_header_is_wrapped_not_confused() {
    let inner = pack(&path_listing(50), &options()).text;
    assert!(inner.starts_with(MAGIC));
    // Packed text given to the packer again.
    let outer = check(&inner, &options());
    assert!(outer.changed);
    assert_eq!(
        unpack(&unpack(&outer.text).unwrap()).unwrap(),
        path_listing(50)
    );

    // A header-like first line on text too small to pack.
    let tiny = "[steno:3 §]\n§1=not a real legend";
    let wrapped = check(tiny, &options());
    assert!(wrapped.text.starts_with("[steno:3 raw]\n\n"));
}

#[test]
fn a_semicolon_after_an_alias_survives() {
    let input: String = (0..40)
        .map(|i| format!("import {{ part{i} }} from \"@scope/package/dist/esm/internal\";\n"))
        .collect();
    let packed = check(&input, &options());
    assert!(packed.changed);
    if packed.text.contains("§1;") {
        assert!(packed
            .text
            .lines()
            .next()
            .unwrap()
            .contains("only ends the number"));
    }
}

#[test]
fn a_body_line_never_looks_like_a_legend_line() {
    let input: String = (0..50)
        .map(|i| format!("export APPLICATION_DEPLOYMENT_REGION_NAME=region-{i}\n"))
        .collect();
    let packed = check(&input, &options());
    assert!(packed.changed);
    let body = packed.text.split_once("\n\n").unwrap().1;
    assert!(body.starts_with("§1;=region-0\n"), "{body}");
    for line in body.lines() {
        let rest = line.strip_prefix('§').unwrap_or("x");
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        assert!(!rest[digits..].starts_with('='), "{line}");
    }
    assert!(packed
        .text
        .lines()
        .next()
        .unwrap()
        .contains("only ends the number"));
}

#[test]
fn a_legend_value_never_holds_a_line_break_of_any_kind() {
    for breaker in ['\u{2028}', '\u{2029}', '\u{85}', '\t'] {
        let input: String = (0..40)
            .map(|i| {
                format!("build {i}: error:{breaker}cannot find module named widgets in /home/user/project/src/components ({i})\n")
            })
            .collect();
        let packed = check(&input, &options());
        for alias in &packed.aliases {
            assert!(!alias.value.contains(breaker), "{alias:?}");
        }
    }
}

#[test]
fn unpack_stops_at_its_size_limit() {
    use steno::pack::unpack_with_limit;
    let bomb = format!(
        "[steno:3 §]\n§1={}\n\n{}",
        "A".repeat(10_000),
        "§1".repeat(3_000)
    );
    assert!(matches!(
        unpack_with_limit(&bomb, 1 << 20),
        Err(UnpackError::TooLarge { limit }) if limit == 1 << 20
    ));
    assert_eq!(
        unpack_with_limit(&bomb, 30_000_000).unwrap().len(),
        30_000_000
    );

    let large = format!(
        "[steno:3 §]\n§1={}\n\n{}",
        "A".repeat(100_000),
        "§1".repeat(1_000)
    );
    assert!(matches!(unpack(&large), Err(UnpackError::TooLarge { .. })));

    // Text within the limit is not affected, and a limit equal to the size is enough.
    let input = path_listing(50);
    let packed = check(&input, &options());
    assert_eq!(unpack_with_limit(&packed.text, input.len()).unwrap(), input);
    assert!(unpack_with_limit(&packed.text, input.len() - 1).is_err());
}

#[test]
fn unusual_shapes_are_handled_in_bounded_work() {
    // Each of these took tens of seconds to minutes before the work was
    // capped. They are kept small enough to finish quickly in a test build
    // only if that cap holds.
    let brackets = format!("{}a", "(".repeat(150_000));
    let quotes = format!("{}a", "\"".repeat(150_000));
    let closers = format!("a{}", ")".repeat(150_000));
    let mut marks = String::new();
    for i in 0..150_000usize {
        marks.push(b"-=+*#~^%&|:;,.!?@$/"[(i * 7 + i / 19) % 19] as char);
    }
    let mut inside_words = String::new();
    for i in 0..1500 {
        for _ in 0..2 {
            inside_words.push_str(&format!("a{i}.phrase number {i} of the listing.b{i}\n"));
        }
    }
    inside_words.push_str(&"a\n".repeat(100_000));
    let listing: String = (0..4000)
        .flat_map(|i| {
            (0..2).map(move |r| {
                format!(
                    "/srv/application/releases/build-{i:05}/public/assets/static/chunks/f{r}.js\n"
                )
            })
        })
        .collect();

    for line in [brackets, quotes, closers, marks] {
        check(&format!("{line}\n{line}\n"), &options());
    }
    check(&inside_words, &options());
    check(&listing, &options());
}

#[test]
fn an_alias_is_a_whole_unit_everywhere_it_is_used() {
    let mut input = String::new();
    for i in 0..40 {
        input.push_str(&format!(
            "src/codec/header.rs:{i}: let value = compute();\n"
        ));
    }
    // The same characters inside longer names must stay untouched.
    input.push_str(
        "mysrc/codec/header.rs:1: x\nsrc/codec/header.rs.bak:2: y\nsrc/codec/header.rs-old:3: z\n",
    );
    let packed = check(&input, &options());
    assert!(packed.changed);
    let body = packed.text.split_once("\n\n").unwrap().1;
    assert!(body.contains("mysrc/codec/header.rs:1: x"));
    assert!(body.contains("src/codec/header.rs.bak:2: y"));
    assert!(body.contains("src/codec/header.rs-old:3: z"));
}

#[test]
fn hashes_versions_and_ids_stay_in_the_body() {
    let mut input = String::new();
    for i in 0..30 {
        input.push_str(&format!(
            "pkg{i} 1.14.10 sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 id 20261226{i:03}\n"
        ));
    }
    for i in 0..30 {
        input.push_str(&format!("/var/lib/application/cache/objects/entry_{i}\n"));
    }
    let packed = check(&input, &options());
    assert!(packed.changed);
    for alias in &packed.aliases {
        assert!(!alias.value.contains("1.14.10"), "{alias:?}");
        assert!(!alias.value.contains("9f86d081"), "{alias:?}");
        assert!(!alias.value.contains("20261226"), "{alias:?}");
    }
}

/// Forty lines that differ only in a counter, so the rest of the line is the
/// one thing worth an alias.
fn repeated(line: impl Fn(usize) -> String) -> String {
    (1..=40).map(|i| line(i) + "\n").collect()
}

#[test]
fn short_hashes_version_ranges_and_grouped_numbers_stay_in_the_body() {
    let cases = [
        (
            repeated(|i| {
                format!("deploy web-{i}: checked out revision 3fa9c1e of origin/main, status ok")
            }),
            "3fa9c1e",
        ),
        (
            repeated(|i| format!("job-{i}: build 7c2d9fa1b3 finished without errors on main")),
            "7c2d9fa1b3",
        ),
        (
            repeated(|i| format!("packages/app-{i}: requires lodash ~4.17.21 from registry")),
            "4.17.21",
        ),
        (
            repeated(|i| format!("app-{i} depends on typescript ^5.4.5 and eslint ^8.57.0 (dev)")),
            "5.4.5",
        ),
        (
            repeated(|i| format!("host-{i}: memory total 1,048,576 kB available for allocation")),
            "048",
        ),
        (
            repeated(|i| format!("host-{i}: page cache holds 1_048_576 entries after warm-up")),
            "048",
        ),
    ];
    for (input, kept) in cases {
        let packed = check(&input, &options());
        for alias in &packed.aliases {
            assert!(!alias.value.contains(kept), "{alias:?}");
        }
    }
}

#[test]
fn an_alias_never_ends_inside_a_time_a_date_or_a_grouped_number() {
    let inputs = [
        repeated(|i| {
            format!(
                "worker-{i}: nightly backup finished at 10:{:02}:02 without errors",
                i + 10
            )
        }),
        repeated(|i| format!("node-{i}: total memory available 1,0{:02},576 kB", i + 10)),
        repeated(|i| {
            format!(
                "job-{i}: last successful run on 12/26/20{:02} by scheduler",
                i + 10
            )
        }),
        repeated(|i| {
            format!(
                "eth{i}: link is up, hardware address 52:54:00:ab:cd:{:02}",
                i + 10
            )
        }),
    ];
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let join = |c: Option<char>| c.is_some_and(|c| matches!(c, ':' | ',' | '/'));
    for input in inputs {
        let packed = check(&input, &options());
        for alias in &packed.aliases {
            // Look at every place in the input where the value stands.
            for (at, _) in input.match_indices(&alias.value) {
                let mut before = input[..at].chars().rev();
                let (b1, b2) = (before.next(), before.next());
                let mut inside = alias.value.chars();
                let (i1, i2) = (inside.next(), inside.next());
                let mut after = input[at + alias.value.len()..].chars();
                let (a1, a2) = (after.next(), after.next());
                let last = alias.value.chars().next_back();
                let cut = (digit(b2) && join(b1) && digit(i1))
                    || (digit(b1) && join(i1) && digit(i2))
                    || (digit(last) && join(a1) && digit(a2));
                // Such a place must have been left alone, so the value still
                // stands there in the packed text.
                if cut {
                    let line = input[..at].matches('\n').count();
                    let packed_line = packed.text.lines().nth(packed.aliases.len() + 2 + line);
                    assert!(
                        packed_line.is_some_and(|l| l.contains(&alias.value)),
                        "{alias:?} cut a number in line {line}"
                    );
                }
            }
        }
    }
}

#[test]
fn twins_that_differ_in_several_numbers_do_not_both_get_an_alias() {
    let mut input = String::new();
    for i in 0..30 {
        input.push_str(&format!(
            "/var/data/shard1/replica1/segments/part_{i}.bin\n"
        ));
        input.push_str(&format!(
            "/var/data/shard2/replica2/segments/part_{i}.bin\n"
        ));
    }
    let packed = check(&input, &options());
    let twins: Vec<_> = packed
        .aliases
        .iter()
        .filter(|a| a.value.contains("shard"))
        .collect();
    assert!(twins.len() <= 1, "{:?}", packed.aliases);
}

#[test]
fn a_byte_order_mark_in_front_of_packed_text_is_ignored() {
    let input = path_listing(50);
    let packed = check(&input, &with(|o| o.checksum = true));
    assert!(packed.changed);
    let saved_by_an_editor = format!("\u{feff}{}", packed.text);
    assert_eq!(unpack(&saved_by_an_editor).unwrap(), input);
}

#[test]
fn text_that_begins_with_a_mark_and_a_header_is_wrapped_too() {
    let input = format!("\u{feff}{}", pack(&path_listing(50), &options()).text);
    let packed = check(&input, &options());
    assert!(packed.changed);
    assert!(packed.text.starts_with("[steno:3 raw]"));
    let counted = packed.tokens.expect("the wrapped form is counted");
    assert!(counted.after > counted.before);
}

#[test]
fn extreme_options_do_not_wrap_around() {
    let input = path_listing(60);
    for change in [
        (|o: &mut PackOptions| o.min_alias_gain = usize::MAX) as fn(&mut PackOptions),
        |o| o.min_saving_tokens = usize::MAX,
        |o| o.min_saving_permille = usize::MAX,
    ] {
        let packed = check(&input, &with(change));
        assert!(!packed.changed, "{:?}", packed.skipped);
    }
}

#[test]
fn near_twins_do_not_both_get_an_alias() {
    let mut input = String::new();
    for i in 0..30 {
        input.push_str(&format!(
            "/srv/app/releases/v1.2.3/public/assets/file_{i}.js\n"
        ));
        input.push_str(&format!(
            "/srv/app/releases/v1.2.4/public/assets/file_{i}.js\n"
        ));
    }
    let packed = check(&input, &options());
    let twins: Vec<_> = packed
        .aliases
        .iter()
        .filter(|a| a.value.contains("/v1.2."))
        .collect();
    assert!(twins.len() <= 1, "{:?}", packed.aliases);
}

#[test]
fn the_checksum_detects_a_changed_body() {
    let input = path_listing(50);
    let with_sum = with(|o| o.checksum = true);
    let packed = check(&input, &with_sum);
    assert!(packed.text.starts_with("[steno:3 § sum="));
    let damaged = packed.text.replace("file_7.tsx", "file_8.tsx");
    assert!(matches!(
        unpack(&damaged),
        Err(UnpackError::ChecksumMismatch { .. })
    ));

    let without = check(&input, &options());
    assert!(without.tokens.unwrap().after < packed.tokens.unwrap().after);
}

#[test]
fn numbering_can_continue_from_an_earlier_text() {
    let input = path_listing(50);
    let packed = check(&input, &with(|o| o.first_alias = 41));
    assert!(packed.changed);
    assert_eq!(packed.aliases[0].number, 41);
    assert!(packed
        .text
        .contains("\n§41=/home/user/project/src/components/widgets\n"));
    assert!(packed.text.contains("\n§41/file_0.tsx\n"));
}

#[test]
fn the_note_can_be_left_out() {
    let input = path_listing(50);
    let packed = check(&input, &with(|o| o.note = false));
    assert!(packed.text.starts_with("[steno:3 §]\n§1="));
}

#[test]
fn another_tokenizer_can_decide() {
    /// Counts characters, so no alias ever looks cheaper than it is in bytes.
    struct Chars;
    impl TokenCounter for Chars {
        fn count(&self, text: &str) -> usize {
            text.chars().count()
        }
        fn name(&self) -> &'static str {
            "chars"
        }
    }
    let input = path_listing(50);
    let packed = pack_with(&input, &options(), &Chars);
    assert!(packed.changed);
    assert_eq!(packed.tokens.unwrap().before, input.chars().count());
    assert_eq!(unpack(&packed.text).unwrap(), input);
}

#[test]
fn every_benchmark_text_restores_exactly_and_is_never_larger() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/corpus");
    let mut seen = 0;
    let mut stack = vec![corpus];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for checksum in [false, true] {
                let packed = check(&text, &with(|o| o.checksum = checksum));
                assert!(O200k.count(&packed.text) <= O200k.count(&text), "{path:?}");
            }
            seen += 1;
        }
    }
    assert!(seen >= 9, "benchmark texts not found");
}

/// A small deterministic generator, so the test needs no extra dependency and
/// a failure can be reproduced from its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const WORDS: &[&str] = &[
    "src",
    "lib",
    "node_modules",
    "components",
    "error",
    "warning",
    "packages",
    "core",
    "utils",
    "index",
    "test",
    "main",
    "config",
    "build",
    "target",
    "debug",
    "deps",
    "README",
    "données",
    "文档",
];
const JOINS: &[&str] = &[
    "/", "/", "/", ".", "-", "_", " ", " ", ": ", ":", "=", ", ", "; ", ";", "@", "\\", "  ", "\t",
];
const ODD: &[&str] = &[
    "§",
    "¶",
    "¿",
    "§1",
    "§12;",
    "¶3=",
    ";",
    ";;",
    "0",
    "9",
    "42",
    "1.2.3",
    "v10.0.1",
    "\"",
    "'",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "<",
    ">",
    "->",
    "`",
    "[steno:3 §]",
    "[steno:3 raw]",
    "\r",
    "deadbeef0123456789",
    "é",
    "→",
    "",
];

fn random_phrase(rng: &mut Rng, parts: usize) -> String {
    let mut out = String::new();
    for i in 0..parts {
        if i > 0 {
            out.push_str(rng.pick(JOINS));
        }
        if rng.below(12) == 0 {
            out.push_str(rng.pick(ODD));
        } else {
            out.push_str(rng.pick(WORDS));
        }
    }
    out
}

fn random_text(rng: &mut Rng) -> String {
    let shared: Vec<String> = (0..1 + rng.below(5))
        .map(|_| {
            let parts = 2 + rng.below(7);
            random_phrase(rng, parts)
        })
        .collect();
    let lines = 5 + rng.below(120);
    let mut out = String::new();
    if rng.below(15) == 0 {
        out.push_str(rng.pick(&[
            "[steno:3 §]\n",
            "[steno:3 raw]\n\n",
            "[steno:3 ",
            "[steno:v2:dict=00000000]\n",
        ]));
    }
    for _ in 0..lines {
        match rng.below(10) {
            0 => {}
            1 => {
                let parts = 1 + rng.below(6);
                out.push_str(&random_phrase(rng, parts));
            }
            _ => {
                if rng.below(4) == 0 {
                    out.push_str(rng.pick(ODD));
                    out.push_str(rng.pick(JOINS));
                }
                out.push_str(&shared[rng.below(shared.len())]);
                out.push_str(rng.pick(JOINS));
                let parts = 1 + rng.below(3);
                out.push_str(&random_phrase(rng, parts));
                if rng.below(3) == 0 {
                    out.push_str(rng.pick(JOINS));
                    out.push_str(&shared[rng.below(shared.len())]);
                    out.push_str(rng.pick(ODD));
                }
            }
        }
        out.push_str(if rng.below(20) == 0 { "\r\n" } else { "\n" });
    }
    if rng.below(3) == 0 {
        out.pop();
    }
    out
}

#[test]
fn generated_texts_always_restore_exactly_and_are_never_larger() {
    let loose = with(|o| {
        o.min_input_bytes = 0;
        o.min_saving_tokens = 1;
        o.min_saving_permille = 0;
        o.min_alias_gain = 1;
    });
    let with_sum = with(|o| o.checksum = true);
    let mut packed_count = 0;
    // Unoptimized test builds are much slower, so they run fewer seeds.
    let seeds = if cfg!(debug_assertions) { 150 } else { 600 };
    for seed in 1..=seeds {
        let mut rng = Rng(u64::wrapping_mul(seed, 0x9e37_79b9_7f4a_7c15) | 1);
        let text = random_text(&mut rng);
        for opts in [&options(), &loose, &with_sum] {
            let packed = std::panic::catch_unwind(|| check(&text, opts))
                .unwrap_or_else(|_| panic!("seed {seed} failed on {text:?}"));
            packed_count += usize::from(packed.skipped.is_none());
        }
    }
    // The generator must really exercise the packing path, not only the skips.
    assert!(
        packed_count * 2 > seeds as usize,
        "only {packed_count} of {seeds} generated texts were packed"
    );
}
