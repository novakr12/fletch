//! Deterministic, dependency-free fuzz and property tests for the parser-heavy
//! parts of Fletch: the calculator, the terminal line buffer, and the fuzzy
//! matcher, plus a performance budget guard for fuzzy ranking.
//!
//! All randomness comes from the tiny `xorshift64` generator below, so every
//! run feeds identical inputs to the code under test, a failure stays
//! reproducible from its seed, and no dev-dependency is added.

use crate::calc;
use crate::fuzzy::{PreparedQuery, fuzzy_match, score_fields};
use crate::scripts::{MAX_LINE_CHARS, TerminalBuffer, strip_ansi};
use std::time::{Duration, Instant};

/// Deterministic `xorshift64` PRNG (period 2^64 - 1).
struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    fn new(seed: u64) -> Self {
        // Zero is a fixed point of xorshift, so fall back to a default seed.
        let state = match seed {
            0 => 0x9E37_79B9_7F4A_7C15,
            other => other,
        };
        Self { state }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    /// Pseudo-random value in `0..bound`, or `0` when `bound` is zero.
    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() % bound as u64) as usize
        }
    }

    /// Random element of a non-empty slice.
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    /// Random character of a non-empty string.
    fn pick_char(&mut self, pool: &str) -> char {
        let chars: Vec<char> = pool.chars().collect();
        *self.pick(&chars)
    }
}

// ---------------------------------------------------------------------------
// Calculator
// ---------------------------------------------------------------------------

/// `calc::evaluate` short-circuits on anything longer than its internal query
/// cap, so generated expressions stay below it to actually reach the parser.
const CALC_QUERY_CAP: usize = 240;

const CALC_ATOMS: &[&str] = &[
    "1",
    "2",
    "0",
    "42",
    "3.5",
    "0.1",
    "1e308",
    "1e-9",
    "-7",
    "0xff",
    "0b1010",
    "0o17",
    "pi",
    "e",
    "tau",
    "sqrt",
    "log2",
    "ln",
    "abs",
    "exp",
    "floor",
    "now",
    "inf",
    "infinity",
    "nan",
    "NaN",
    "1_000",
    "999999999999999999999999",
    "0xdeadbeef",
    "1e400",
    "1e-400",
    "2 ^ 99999",
];

const CALC_OPERATORS: &[&str] = &[
    "+", "-", "*", "/", "%", "^", "×", "÷", "−", "**", "//", "(", ")", " ", " to ", " in ", " of ",
];

const CALC_UNICODE: &[&str] = &[
    "×", "÷", "−", "（", "）", "２", "π", "∞", "🎉", "世界", "שלום", "café", "ﬀ", "\u{0}",
];

const CALC_ADVERSARIAL: &[&str] = &[
    "",
    " ",
    "\t\n",
    "1 / 0",
    "0 / 0",
    "1 % 0",
    "0 ^ 0",
    "-1 ^ 0.5",
    "sqrt(-1)",
    "ln(0)",
    "ln(-5)",
    "log10(0)",
    "exp(100000)",
    "2 ^ 99999",
    "9 ^ 9 ^ 9",
    "1e308 * 1e308",
    "1e400",
    "-1e400",
    "1e-400",
    "inf",
    "-inf",
    "infinity",
    "NaN",
    "nan + 1",
    "inf * 0",
    "1/0 + 1/0",
    "()",
    "(",
    ")",
    "((()))",
    "1 +",
    "* 1",
    "1 ** 2",
    "1 // 2",
    "2 × 3 ÷ 4",
    "1 − 1",
    "（1 + 2）",
    "２＋３",
    "1,5 km to m",
    "1 km to zzz",
    "nan c to f",
    "inf km to m",
    "5 km to kg",
    "1 tb to pb",
    "1 pb to bits",
    "#ff",
    "#gggggg",
    "#1234567",
    "rgb(1,2)",
    "rgb(1, 2, 3, 4, 5)",
    "rgba(300, -1, 2, 9)",
    "rgb(,,,)",
    "now",
    "1700000000",
    "9999999999999",
    "100 + nan%",
    "inf% of 100",
    "100% of inf",
    "1e999% of 1e999",
    "e",
    "E",
    "e * 2",
    "0x",
    "0b2",
    "0o8",
    "1_000 + 1",
    "1 2 3",
    "1..2 + 1",
    "..5 + 1",
    "1e + 1",
    "1e+ + 1",
    "🎉 + 1",
    "שלום",
    "日本語",
];

/// Longest prefix of `s` that fits in `max_chars` characters.
fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

/// `calc::evaluate` must never panic, and whenever it accepts a query the
/// rendered result must be a finite number or a non-numeric rendering.
fn check_calc(input: &str) {
    let Some(result) = calc::evaluate(input) else {
        return;
    };
    assert!(!result.display.is_empty(), "empty display for {input:?}");
    assert!(!result.copy_value.is_empty(), "empty value for {input:?}");
    for field in [result.display.as_str(), result.copy_value.as_str()] {
        let lower = field.to_ascii_lowercase();
        assert!(
            !lower.contains("nan") && !lower.contains("inf") && !lower.contains('∞'),
            "non-finite result {field:?} for {input:?}"
        );
    }
}

fn random_calc_expression(rng: &mut XorShift64) -> String {
    let mut out = String::new();
    let parts = 1 + rng.below(9);
    for _ in 0..parts {
        match rng.below(12) {
            0 => out.push('('),
            1 => out.push(')'),
            2 => {
                // Deeply nested parentheses around a single atom.
                let depth = 1 + rng.below(24);
                out.push_str(&"(".repeat(depth));
                out.push_str(rng.pick(CALC_ATOMS));
                out.push_str(&")".repeat(depth));
            }
            3..=7 => out.push_str(rng.pick(CALC_ATOMS)),
            8..=10 => out.push_str(rng.pick(CALC_OPERATORS)),
            _ => out.push_str(rng.pick(CALC_UNICODE)),
        }
    }
    truncate_chars(&out, CALC_QUERY_CAP).to_string()
}

#[test]
fn evaluate_never_panics_or_returns_non_finite_values() {
    let mut rng = XorShift64::new(0x5EED_1234_ABCD_9876);
    let mut evaluated = 0usize;

    for input in CALC_ADVERSARIAL {
        check_calc(input);
        evaluated += 1;
    }

    // Deep nesting and long operator chains stay just under the query cap.
    check_calc(&format!("{}1{}", "(".repeat(200), ")".repeat(200)));
    check_calc(&format!("1{}", " + 1".repeat(120)));
    check_calc(&format!("2{}", "^2".repeat(150)));
    evaluated += 3;

    for _ in 0..4_100 {
        let expr = random_calc_expression(&mut rng);
        check_calc(&expr);
        evaluated += 1;
    }

    // Raw byte noise (lossy UTF-8) must be rejected, never panic.
    for _ in 0..400 {
        let len = 1 + rng.below(24);
        let mut bytes = Vec::with_capacity(len);
        for _ in 0..len {
            bytes.push((rng.next_u64() & 0xFF) as u8);
        }
        let noisy = String::from_utf8_lossy(&bytes).into_owned();
        check_calc(&noisy);
        evaluated += 1;
    }

    assert!(evaluated >= 4_000, "ran only {evaluated} calc cases");
}

// ---------------------------------------------------------------------------
// Terminal buffer
// ---------------------------------------------------------------------------

const TERMINAL_FRAGMENTS: &[&str] = &[
    "\x1b[",
    "\x1b]",
    "\x1b(B",
    "\x1bP1$q",
    "\x1b_",
    "\x1b\\",
    "\x1b[0m",
    "\x1b[1;31m",
    "\x1b[2K",
    "\x1b[1G",
    "\x1b[3D",
    "\x1b[2A",
    "\x1b[0J",
    "\x1b[999999B",
    "\x1b[999999C",
    "\x1b[?25l",
    "\x1b[>0c",
    "\x1b7",
    "\x1b8",
    "\x1b[s",
    "\x1b[u",
    "\x1b]0;title\x07",
    "\x1b]7501;state=working:progress=53",
    "\x07",
    "\x18",
    "\x1a",
    "\r",
    "\n",
    "\r\n",
    "\x08",
    "\x08\x08",
    "\t",
    "\x7f",
    "\x0b",
    "\x0c",
    "hello",
    "世界",
    "🎉",
    "e\u{301}",
    "Ωμέγα",
    "Ћирилица",
    "  ",
];

const CSI_FINALS: &[u8] = b"ABCDEFGHJKLMSTXfmsu";

const TERMINAL_TEXT: &str = "abcx -_09éßЖжÅ日🎉Ωש\u{301}";

fn random_lossy_utf8(rng: &mut XorShift64) -> String {
    let len = 1 + rng.below(16);
    let mut bytes = Vec::with_capacity(len);
    for _ in 0..len {
        bytes.push((rng.next_u64() & 0xFF) as u8);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn random_terminal_chunk(rng: &mut XorShift64) -> String {
    let mut out = String::new();
    let parts = 1 + rng.below(6);
    for _ in 0..parts {
        match rng.below(8) {
            0..=4 => out.push_str(rng.pick(TERMINAL_FRAGMENTS)),
            5 => {
                // CSI sequence with arbitrary numeric parameters.
                out.push_str("\x1b[");
                for p in 0..rng.below(4) {
                    if p > 0 {
                        out.push(';');
                    }
                    out.push_str(&rng.below(100_000).to_string());
                }
                out.push(char::from(*rng.pick(CSI_FINALS)));
            }
            6 => {
                // Plain text drawn from a multi-byte friendly alphabet.
                for _ in 0..(1 + rng.below(10)) {
                    out.push(rng.pick_char(TERMINAL_TEXT));
                }
            }
            _ => out.push_str(&random_lossy_utf8(rng)),
        }
    }
    out
}

#[test]
fn terminal_buffer_never_panics_on_fuzzed_ansi_chunks() {
    let mut chunks = 0usize;
    for &seed in &[1u64, 0xDEAD_BEEF, 0x0F1E_2D3C_4B5A_6978] {
        for max_lines in [1usize, 8, 64] {
            let mut rng = XorShift64::new(seed ^ ((max_lines as u64) << 32));
            let mut buf = TerminalBuffer::new(max_lines);
            for round in 0..420 {
                let chunk = random_terminal_chunk(&mut rng);
                buf.push_str(&chunk);
                chunks += 1;

                assert!(
                    buf.len() <= max_lines,
                    "scrollback holds {} lines, cap is {max_lines}, chunk {chunk:?}",
                    buf.len()
                );
                if round % 64 == 0 {
                    let lengths = buf.iter_lines().map(|line| line.chars().count());
                    let longest = lengths.max().unwrap_or(0);
                    assert!(
                        longest <= MAX_LINE_CHARS,
                        "line of {longest} chars after chunk {chunk:?}"
                    );
                }

                // The accessors and the stateless stripper see the same input.
                let _ = buf.current_line();
                let _ = strip_ansi(&chunk);
            }

            assert_eq!(buf.len(), buf.iter_lines().count());
            let joined = buf.join_lines();
            assert_eq!(
                joined.matches('\n').count(),
                buf.len().saturating_sub(1),
                "join_lines must only add line separators"
            );
        }
    }

    assert!(chunks >= 3_000, "ran only {chunks} terminal chunks");
}

#[test]
fn terminal_buffer_handles_utf8_split_across_chunks() {
    // Escape sequences and multi-byte UTF-8 delivered one scalar at a time
    // must produce exactly the same line buffer as a single big chunk.
    let text = "Ћирилица 🎉 café 世界 e\u{301}\x1b[1m粗体\x1b[0m Ωμέγα\r\n\u{1b}[2Ktail";

    let mut whole = TerminalBuffer::new(16);
    whole.push_str(text);

    let mut split = TerminalBuffer::new(16);
    for ch in text.chars() {
        let mut buf = [0u8; 4];
        split.push_str(ch.encode_utf8(&mut buf));
        assert!(split.len() <= 16);
    }

    assert_eq!(split.join_lines(), whole.join_lines());
    assert!(split.join_lines().chars().count() > 20);
}

// ---------------------------------------------------------------------------
// Fuzzy matching
// ---------------------------------------------------------------------------

const FUZZ_ALPHABETS: &[&str] = &[
    "abcdefghijklmnopqrstuvwxyz",
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    "0123456789 _-./",
    "čćžšđČĆŽŠĐ",
    "абвгдђежзијклљмнњопрстћуфхцчџш",
    "АБВГДЂЕЖЗИЈКЛЉМНЊОПРСТЋУФХЦЧЏШ",
    "日本語中文한국어",
    "😀🎉🚀🧪🔥👨‍👩‍👧‍👦🇷🇸",
    "éàüñçßİıÅØÆœ",
    "αβγδεζηθΩμέγα",
    "ab",
];

fn random_unicode_text(rng: &mut XorShift64) -> String {
    let pool = *rng.pick(FUZZ_ALPHABETS);
    let chars: Vec<char> = pool.chars().collect();
    let len = 1 + rng.below(24);
    let mut out = String::new();
    for _ in 0..len {
        out.push(*rng.pick(&chars));
    }
    out
}

/// Every reported index must be a valid character offset into `target`, and the
/// indices must be strictly ascending.
fn assert_valid_indices(query: &str, target: &str, indices: &[usize]) {
    let char_count = target.chars().count();
    let mut previous: Option<usize> = None;
    for &index in indices {
        assert!(
            index < char_count,
            "index {index} outside {char_count} chars of {target:?} for query {query:?}"
        );
        if let Some(prev) = previous {
            assert!(
                index > prev,
                "indices {indices:?} not ascending: {target:?}"
            );
        }
        previous = Some(index);
    }
}

fn check_fuzzy(query: &str, target: &str) {
    let query_chars = query.trim().chars().count();

    let direct = fuzzy_match(query, target);
    if let Some(matched) = &direct {
        assert_valid_indices(query, target, &matched.indices);
        assert!(matched.indices.len() <= query_chars);
    }

    let prepared = PreparedQuery::new(query);
    assert_eq!(
        prepared.score_only(target).is_some(),
        direct.is_some(),
        "score_only disagrees with fuzzy_match for {query:?} in {target:?}"
    );

    let fields = prepared.score_fields(target, "Open a shell session", &["keyword", target]);
    if let Some(matched) = &fields {
        assert_valid_indices(query, target, &matched.indices);
        assert!(matched.indices.len() <= query_chars);
    }

    let scored = score_fields(query, target, "Terminal emulator", &["shell", target]);
    if let Some(matched) = &scored {
        assert_valid_indices(query, target, &matched.indices);
        assert!(matched.indices.len() <= query_chars);
    }
}

#[test]
fn fuzzy_matching_never_panics_and_returns_valid_indices() {
    let mut rng = XorShift64::new(0xC0FF_EE12_3456_789A);
    let mut cases = 0usize;

    for _ in 0..2_500 {
        let target = random_unicode_text(&mut rng);
        let query = match rng.below(4) {
            0 => {
                // A contiguous slice of the target: always a valid subsequence.
                let chars: Vec<char> = target.chars().collect();
                let start = rng.below(chars.len());
                let end = start + 1 + rng.below(chars.len() - start);
                chars[start..end].iter().collect::<String>()
            }
            1 => {
                // Every other character of a prefix: also a valid subsequence.
                let chars: Vec<char> = target.chars().collect();
                let end = 1 + rng.below(chars.len());
                chars[..end].iter().step_by(2).collect::<String>()
            }
            2 => random_unicode_text(&mut rng),
            _ => {
                // Whitespace-padded query: the trimming path must stay safe.
                let mut padded = String::new();
                if rng.below(2) == 0 {
                    padded.push(' ');
                }
                padded.push_str(&random_unicode_text(&mut rng));
                if rng.below(2) == 0 {
                    padded.push('\t');
                }
                padded
            }
        };
        check_fuzzy(&query, &target);
        cases += 1;

        // A query copied from the start of the target must always be found.
        let chars: Vec<char> = target.chars().collect();
        let prefix_len = 1 + rng.below(chars.len().min(4));
        let prefix: String = chars[..prefix_len].iter().collect();
        if !prefix.is_empty() && prefix.trim() == prefix.as_str() {
            assert!(
                fuzzy_match(&prefix, &target).is_some(),
                "prefix {prefix:?} of {target:?} must match"
            );
            check_fuzzy(&prefix, &target);
            cases += 1;
        }
    }

    assert!(cases >= 2_000, "expected 2,000+ fuzzy pairs, ran {cases}");
}

// ---------------------------------------------------------------------------
// Performance budget
// ---------------------------------------------------------------------------

const RANK_NAMES: &[&str] = &[
    "Terminal",
    "Files",
    "Firefox",
    "Calculator",
    "Settings",
    "Editor",
    "Screenshot",
    "Clipboard",
    "Passwords",
    "Music",
    "Notes",
    "Backup",
];

const RANK_DESCRIPTIONS: &[&str] = &[
    "Open a shell session",
    "Browse local files",
    "Web browser window",
    "Evaluate expressions",
    "System preferences",
    "Plain text editor",
];

fn synthetic_entries(count: usize) -> Vec<(String, String)> {
    (0..count)
        .map(|i| {
            let name = RANK_NAMES[i % RANK_NAMES.len()];
            let description = RANK_DESCRIPTIONS[(i / 3) % RANK_DESCRIPTIONS.len()];
            (format!("{name} {i:04}"), description.to_string())
        })
        .collect()
}

fn rank_entries(query: &PreparedQuery, entries: &[(String, String)]) -> Vec<(i32, usize)> {
    let mut scored: Vec<(i32, usize)> = Vec::with_capacity(entries.len());
    for (index, (primary, secondary)) in entries.iter().enumerate() {
        if let Some(matched) = query.score_fields(primary, secondary, &[]) {
            scored.push((matched.score, index));
        }
    }
    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(20);
    scored
}

#[test]
fn ranking_ten_thousand_entries_stays_within_the_performance_budget() {
    let entries = synthetic_entries(10_000);
    let query = PreparedQuery::new("trm");

    // Warm the code path up so the budget measures steady-state ranking.
    let warmed = rank_entries(&query, &entries[..1_000]);
    assert_eq!(warmed.len(), 20);

    let started = Instant::now();
    let ranked = rank_entries(&query, &entries);
    let elapsed = started.elapsed();

    assert_eq!(ranked.len(), 20);
    assert!(
        ranked.windows(2).all(|pair| pair[0].0 >= pair[1].0),
        "ranking must be sorted by descending score"
    );
    assert!(
        elapsed < Duration::from_millis(500),
        "ranking 10,000 fuzzy entries took {elapsed:?} (budget 500ms)"
    );
}
