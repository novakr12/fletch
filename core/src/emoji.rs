//! Offline emoji and symbol table with a tiny keyword search.
//!
//! The table is curated by hand: it covers the emojis and typographic symbols
//! people actually paste into chats, notes and code, and it never touches the
//! network, so `:name` lookups work on a plane or in a locked-down desktop.

/// A single entry of the built-in emoji table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmojiEntry {
    pub glyph: &'static str,
    pub name: &'static str,
    pub keywords: &'static str,
}

const fn entry(glyph: &'static str, name: &'static str, keywords: &'static str) -> EmojiEntry {
    EmojiEntry {
        glyph,
        name,
        keywords,
    }
}

/// Score bonus for an entry whose name matched the query.
const NAME_BONUS: i32 = 25;
/// Score of a query that is exactly the glyph itself.
const GLYPH_SCORE: i32 = 130;
/// Shortest query that is still worth a loose subsequence match.
const MIN_SUBSEQUENCE_LEN: usize = 3;

/// Curated emoji and symbol table. Order matters: the first entries are the
/// ones `:` on its own suggests.
const EMOJIS: &[EmojiEntry] = &[
    // Faces
    entry("😀", "grinning face", "happy smile grin joy face"),
    entry("😃", "grinning face with big eyes", "happy smile joy face"),
    entry(
        "😄",
        "grinning face with smiling eyes",
        "happy laugh smile face",
    ),
    entry("😁", "beaming face with smiling eyes", "grin smile face"),
    entry("😆", "grinning squinting face", "laugh happy face"),
    entry("😅", "grinning face with sweat", "relief phew face"),
    entry("😂", "face with tears of joy", "laugh lol funny cry face"),
    entry("🤣", "rolling on the floor laughing", "rofl lol laugh face"),
    entry("🙂", "slightly smiling face", "smile face"),
    entry("🙃", "upside-down face", "silly irony face"),
    entry("😉", "winking face", "wink face"),
    entry("😊", "smiling face with smiling eyes", "blush happy face"),
    entry("😇", "smiling face with halo", "angel innocent face"),
    entry("🥰", "smiling face with hearts", "love adore face"),
    entry("😍", "smiling face with heart-eyes", "love crush face"),
    entry("🤩", "star-struck", "excited wow star face"),
    entry("😘", "face blowing a kiss", "kiss love face"),
    entry("😋", "face savoring food", "yum tasty face"),
    entry("😜", "winking face with tongue", "silly tongue face"),
    entry("🤪", "zany face", "crazy goofy face"),
    entry("🤔", "thinking face", "hmm think consider face"),
    entry("🤨", "face with raised eyebrow", "suspicious doubt face"),
    entry("😶", "face without mouth", "silent speechless face"),
    entry("🙄", "face with rolling eyes", "whatever eyes face"),
    entry("😏", "smirking face", "smirk face"),
    entry("😴", "sleeping face", "sleep zzz tired face"),
    entry("😷", "face with medical mask", "sick mask face"),
    entry("🤒", "face with thermometer", "sick fever ill face"),
    entry("🥳", "partying face", "celebrate party face"),
    entry("😎", "smiling face with sunglasses", "cool face"),
    entry("😕", "confused face", "unsure puzzled face"),
    entry("😢", "crying face", "sad tear face"),
    entry("😭", "loudly crying face", "sob sad face"),
    entry("😤", "face with steam from nose", "huff triumph face"),
    entry("😡", "enraged face", "angry mad face"),
    entry("🥺", "pleading face", "please puppy face"),
    entry("😱", "face screaming in fear", "shock scream face"),
    entry("🤯", "exploding head", "mind blown face"),
    entry("🥶", "cold face", "freezing face"),
    entry("🥵", "hot face", "heat sweat face"),
    // Hands and people
    entry("👋", "waving hand", "hi hello bye wave hand"),
    entry("🤚", "raised back of hand", "hand stop"),
    entry("✋", "raised hand", "hand stop highfive"),
    entry("🖖", "vulcan salute", "spock hand"),
    entry("👌", "ok hand", "perfect okay hand"),
    entry("🤌", "pinched fingers", "italian hand"),
    entry("✌️", "victory hand", "peace hand"),
    entry("🤞", "crossed fingers", "luck hope hand"),
    entry("🤟", "love-you gesture", "hand love"),
    entry("🤘", "sign of the horns", "rock metal hand"),
    entry("🤙", "call me hand", "hand call"),
    entry("👈", "backhand index pointing left", "point left hand"),
    entry("👉", "backhand index pointing right", "point right hand"),
    entry("👆", "backhand index pointing up", "point up hand"),
    entry("👇", "backhand index pointing down", "point down hand"),
    entry("☝️", "index pointing up", "point up hand"),
    entry("👍", "thumbs up", "like yes approve good hand"),
    entry("👎", "thumbs down", "dislike no bad hand"),
    entry("✊", "raised fist", "power hand"),
    entry("👊", "oncoming fist", "punch fist hand"),
    entry("👏", "clapping hands", "applause bravo clap hand"),
    entry("🙌", "raising hands", "hooray celebrate hand"),
    entry("🙏", "folded hands", "please thanks pray hand"),
    entry("💪", "flexed biceps", "strong muscle arm"),
    entry("🤝", "handshake", "deal agreement hand"),
    entry("👀", "eyes", "look see watch eyes"),
    // Hearts and marks of affection
    entry("❤️", "red heart", "love heart"),
    entry("🧡", "orange heart", "love heart"),
    entry("💛", "yellow heart", "love heart"),
    entry("💚", "green heart", "love heart"),
    entry("💙", "blue heart", "love heart"),
    entry("💜", "purple heart", "love heart"),
    entry("🖤", "black heart", "dark heart"),
    entry("🤍", "white heart", "pure heart"),
    entry("💔", "broken heart", "sad breakup heart"),
    entry("💖", "sparkling heart", "love heart"),
    entry("💗", "growing heart", "love heart"),
    entry("💓", "beating heart", "love heart"),
    entry("💘", "heart with arrow", "love cupid heart"),
    entry("💝", "heart with ribbon", "gift heart"),
    // Arrows, playback and refresh glyphs
    entry("→", "right arrow", "arrow next right"),
    entry("←", "left arrow", "arrow back left"),
    entry("↑", "up arrow", "arrow up"),
    entry("↓", "down arrow", "arrow down"),
    entry("↔", "left-right arrow", "arrow swap horizontal"),
    entry("↕", "up-down arrow", "arrow vertical"),
    entry("↗", "up-right arrow", "arrow diagonal"),
    entry("↘", "down-right arrow", "arrow diagonal"),
    entry("↖", "up-left arrow", "arrow diagonal"),
    entry("↙", "down-left arrow", "arrow diagonal"),
    entry("⇒", "rightwards double arrow", "implies arrow"),
    entry("⇐", "leftwards double arrow", "arrow"),
    entry("⇔", "left right arrow", "iff arrow"),
    entry("↩", "left arrow curving right", "undo return arrow"),
    entry("↪", "right arrow curving left", "redo arrow"),
    entry(
        "🔄",
        "counterclockwise arrows button",
        "refresh reload sync",
    ),
    entry("🔁", "repeat button", "loop repeat"),
    entry("🔀", "shuffle button", "random shuffle"),
    entry("▶️", "play button", "play start media"),
    entry("⏸️", "pause button", "pause media"),
    entry("⏹️", "stop button", "stop media"),
    entry("⏭️", "next track button", "next track skip"),
    entry("⏮️", "last track button", "previous track back"),
    entry("⏩", "fast-forward button", "fast forward"),
    entry("⏪", "fast reverse button", "rewind back"),
    // Checkmarks, status and dots
    entry("✅", "check mark button", "done ok yes check"),
    entry("✔️", "check mark", "yes tick check"),
    entry("☑️", "check box with check", "todo done check"),
    entry("❌", "cross mark", "no wrong failed"),
    entry("✖️", "multiply sign", "times cross"),
    entry("❎", "cross mark button", "no cross"),
    entry("❗", "exclamation mark", "warning important alert"),
    entry("❓", "question mark", "help question"),
    entry("⚠️", "warning", "caution alert warning"),
    entry("🚫", "prohibited", "no forbidden blocked"),
    entry("⛔", "no entry", "stop forbidden"),
    entry("💯", "hundred points", "100 perfect score"),
    entry("🆕", "new button", "new fresh"),
    entry("🔴", "red circle", "dot record"),
    entry("🟢", "green circle", "dot ok"),
    entry("🟡", "yellow circle", "dot"),
    entry("🔵", "blue circle", "dot"),
    entry("⚪", "white circle", "dot"),
    entry("⚫", "black circle", "dot"),
    // Objects and everyday symbols
    entry("⭐", "star", "favorite star"),
    entry("🌟", "glowing star", "shine star"),
    entry("✨", "sparkles", "magic shine sparkle"),
    entry("🔥", "fire", "hot flame lit"),
    entry("💡", "light bulb", "idea bulb"),
    entry("🔒", "locked", "lock secure private"),
    entry("🔓", "unlocked", "unlock open"),
    entry("🔑", "key", "password key"),
    entry("🔍", "magnifying glass tilted left", "search find zoom"),
    entry("🛠️", "hammer and wrench", "tools build fix"),
    entry("⚙️", "gear", "settings config gear"),
    entry("🧹", "broom", "clean sweep"),
    entry("🗑️", "wastebasket", "trash delete remove"),
    entry("📋", "clipboard", "copy paste clipboard"),
    entry("📌", "pushpin", "pin mark"),
    entry("📎", "paperclip", "attach clip"),
    entry("✂️", "scissors", "cut scissors"),
    entry("📝", "memo", "note write memo"),
    entry("📅", "calendar", "date calendar"),
    entry("⏰", "alarm clock", "time alarm"),
    entry("⌛", "hourglass done", "time wait"),
    entry("🔔", "bell", "notify alarm bell"),
    entry("🔕", "bell with slash", "mute silent"),
    entry("🚀", "rocket", "launch ship deploy"),
    entry("🎉", "party popper", "celebrate party"),
    entry("🎯", "bullseye", "target goal focus"),
    entry("🏆", "trophy", "win award trophy"),
    entry("👑", "crown", "king queen"),
    entry("🐛", "bug", "error debug bug"),
    entry("💎", "gem stone", "diamond gem"),
    entry("🧩", "puzzle piece", "plugin puzzle"),
    // Tech and devices
    entry("💻", "laptop", "computer code laptop"),
    entry("🖥️", "desktop computer", "monitor screen"),
    entry("⌨️", "keyboard", "typing keyboard"),
    entry("🖱️", "computer mouse", "click mouse"),
    entry("📱", "mobile phone", "phone mobile"),
    entry("📷", "camera", "photo camera"),
    entry("🎧", "headphone", "music audio headphone"),
    entry("🎵", "musical note", "music note"),
    entry("🎶", "musical notes", "music notes"),
    entry("🔊", "speaker high volume", "sound volume"),
    entry("🔇", "muted speaker", "mute silence"),
    entry("🔋", "battery", "power battery"),
    entry("📶", "antenna bars", "signal wifi network"),
    entry("🌐", "globe with meridians", "web internet globe"),
    entry("💾", "floppy disk", "save disk"),
    entry("📁", "file folder", "folder directory"),
    entry("📄", "page facing up", "file document page"),
    entry("📈", "chart increasing", "up graph trending"),
    entry("📉", "chart decreasing", "down graph trending"),
    // Weather and nature
    entry("☀️", "sun", "sunny weather"),
    entry("⛅", "sun behind cloud", "partly cloudy weather"),
    entry("☁️", "cloud", "cloudy weather"),
    entry("🌧️", "cloud with rain", "rain weather"),
    entry("⛈️", "cloud with lightning and rain", "storm thunder"),
    entry("❄️", "snowflake", "snow cold winter"),
    entry("⛄", "snowman", "snow winter"),
    entry("💧", "droplet", "water drop"),
    entry("🌊", "water wave", "ocean sea wave"),
    entry("🌈", "rainbow", "colors pride"),
    entry("🌙", "crescent moon", "night moon"),
    entry("🌡️", "thermometer", "temperature heat"),
    entry("☔", "umbrella with rain drops", "rain umbrella"),
    entry("🌪️", "tornado", "wind storm"),
    // Food and drink
    entry("☕", "hot beverage", "coffee tea drink"),
    entry("🍵", "teacup without handle", "tea drink"),
    entry("🍺", "beer mug", "beer drink pub"),
    entry("🍷", "wine glass", "wine drink"),
    entry("🍎", "red apple", "fruit apple"),
    entry("🍕", "pizza", "food pizza"),
    entry("🍔", "hamburger", "burger food"),
    entry("🍟", "french fries", "fries food"),
    entry("🍰", "shortcake", "cake dessert"),
    entry("🎂", "birthday cake", "party cake"),
    entry("🍫", "chocolate bar", "sweet chocolate"),
    entry("🥗", "green salad", "salad healthy"),
    // Math, currency and typography
    entry("×", "multiplication sign", "times multiply math"),
    entry("÷", "division sign", "divide math"),
    entry("±", "plus-minus sign", "plus minus math"),
    entry("≠", "not equal to", "not equal math"),
    entry("≈", "almost equal to", "approx math"),
    entry("≤", "less-than or equal to", "math compare"),
    entry("≥", "greater-than or equal to", "math compare"),
    entry("∞", "infinity", "endless math"),
    entry("√", "square root", "root math"),
    entry("∑", "n-ary summation", "sum math"),
    entry("∫", "integral", "calculus math"),
    entry("π", "greek small letter pi", "pi math"),
    entry("°", "degree sign", "degree temperature angle"),
    entry("µ", "micro sign", "micro unit"),
    entry("€", "euro sign", "euro currency money"),
    entry("£", "pound sign", "pound currency money"),
    entry("¥", "yen sign", "yen currency money"),
    entry("©", "copyright sign", "copyright legal"),
    entry("®", "registered sign", "registered legal"),
    entry("™", "trade mark sign", "trademark legal"),
    entry("§", "section sign", "section paragraph"),
    entry("¶", "pilcrow sign", "paragraph pilcrow"),
    entry("•", "bullet", "dot list bullet"),
    entry("…", "horizontal ellipsis", "dots more ellipsis"),
    entry("—", "em dash", "dash punctuation"),
    entry("–", "en dash", "dash range"),
    entry("½", "vulgar fraction one half", "half fraction"),
    entry("¼", "vulgar fraction one quarter", "quarter fraction"),
    entry("¾", "vulgar fraction three quarters", "fraction"),
    entry("²", "superscript two", "squared math"),
    entry("³", "superscript three", "cubed math"),
    entry("‰", "per mille sign", "permille percent"),
    entry("✓", "check mark", "tick yes check"),
    entry("★", "black star", "star favorite"),
    entry("♥", "heart suit", "heart love cards"),
    entry("♪", "eighth note", "music note"),
    // Keyboard and modifier symbols
    entry("⌘", "command key", "command cmd mac key"),
    entry("⌥", "option key", "option alt key"),
    entry("⇧", "shift key", "shift key"),
    entry("⌃", "control key", "control ctrl key"),
    entry("↵", "return symbol", "enter return key"),
    entry("⌫", "erase to the left", "backspace delete key"),
    entry("⎋", "escape symbol", "escape esc key"),
    entry("⇥", "right tab arrow", "tab key"),
    entry("⌦", "delete forward", "delete key"),
    entry("⇪", "shift lock", "caps lock key"),
];

/// Number of curated entries in the built-in table.
pub fn len() -> usize {
    EMOJIS.len()
}

/// Every entry of the built-in table, in display order.
pub fn all() -> &'static [EmojiEntry] {
    EMOJIS
}

/// Look up emojis and symbols for a `:query`.
///
/// The query may be written as `:smile`, `:smile:` or plain `smile`; an empty
/// query (`:`) returns the first `limit` entries so the picker stays useful
/// before the user types anything.
pub fn search_emojis(query: &str, limit: usize) -> Vec<&'static EmojiEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let needle = query.trim().trim_matches(':').trim().to_lowercase();
    if needle.is_empty() {
        return EMOJIS.iter().take(limit).collect();
    }

    let mut scored: Vec<(i32, &'static EmojiEntry)> = EMOJIS
        .iter()
        .filter_map(|entry| score_entry(entry, &needle).map(|score| (score, entry)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(b.1.name)));
    scored.into_iter().take(limit).map(|(_, e)| e).collect()
}

fn score_entry(entry: &EmojiEntry, needle: &str) -> Option<i32> {
    if entry.glyph == needle {
        return Some(GLYPH_SCORE);
    }
    let mut best = score_text(entry.name, needle).map(|score| score + NAME_BONUS);
    for keyword in std::iter::once(entry.keywords).chain(entry.keywords.split(' ')) {
        if keyword.is_empty() {
            continue;
        }
        if let Some(score) = score_text(keyword, needle) {
            best = Some(best.map_or(score, |current| current.max(score)));
        }
    }
    best
}

fn score_text(haystack: &str, needle: &str) -> Option<i32> {
    let hay = haystack.to_lowercase();
    if hay == needle {
        return Some(100);
    }
    if hay.starts_with(needle) {
        return Some(90);
    }
    if hay.split(' ').any(|word| word.starts_with(needle)) {
        return Some(75);
    }
    if hay.contains(needle) {
        return Some(60);
    }
    if needle.chars().count() < MIN_SUBSEQUENCE_LEN {
        return None;
    }
    subsequence_gaps(&hay, needle).map(|gaps| (40 - gaps).max(5))
}

/// Skipped characters needed to find `needle` as a subsequence of `haystack`.
fn subsequence_gaps(haystack: &str, needle: &str) -> Option<i32> {
    let mut chars = haystack.chars();
    let mut gaps = 0i32;
    for want in needle.chars() {
        loop {
            match chars.next() {
                Some(ch) if ch == want => break,
                Some(_) => gaps += 1,
                None => return None,
            }
        }
    }
    Some(gaps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn table_is_populated_and_well_formed() {
        assert!(len() > 150, "table has {} entries", len());
        let mut glyphs = HashSet::new();
        for entry in all() {
            assert!(!entry.glyph.is_empty(), "empty glyph in table");
            assert!(!entry.name.is_empty(), "{} has no name", entry.glyph);
            assert!(
                !entry.keywords.is_empty(),
                "{} has no keywords",
                entry.glyph
            );
            assert!(glyphs.insert(entry.glyph), "duplicate {}", entry.glyph);
        }
    }

    #[test]
    fn a_bare_colon_lists_the_top_entries_in_table_order() {
        let top = search_emojis(":", 10);
        assert_eq!(top.len(), 10);
        let expected: Vec<_> = all().iter().take(10).collect();
        assert_eq!(top, expected);
        assert_eq!(search_emojis("", 4).len(), 4);
        assert_eq!(search_emojis(":", 10_000).len(), len());
        assert!(search_emojis(":", 0).is_empty());
    }

    #[test]
    fn names_and_keywords_both_match() {
        let smile = search_emojis(":smile", 8);
        assert!(!smile.is_empty());
        assert!(
            smile
                .iter()
                .any(|e| e.name.contains("smil") || e.keywords.contains("smil"))
        );

        let coffee = search_emojis(":COFFEE", 3);
        assert_eq!(coffee[0].glyph, "☕");

        let hearts = search_emojis(":heart", 12);
        assert!(hearts.iter().any(|e| e.glyph == "❤️"));
    }

    #[test]
    fn common_symbols_are_reachable_by_name() {
        let arrows: Vec<_> = search_emojis(":arrow", 12)
            .iter()
            .map(|e| e.glyph)
            .collect();
        assert!(arrows.contains(&"→"), "{arrows:?}");
        assert!(arrows.contains(&"←"), "{arrows:?}");

        let checks: Vec<_> = search_emojis(":check", 8).iter().map(|e| e.glyph).collect();
        assert!(checks.contains(&"✓"), "{checks:?}");
        assert!(checks.contains(&"✅"), "{checks:?}");

        assert!(checks.contains(&search_emojis(":check:", 1)[0].glyph));
        assert_eq!(search_emojis("→", 1)[0].glyph, "→");
        assert_eq!(search_emojis(":euro", 1)[0].glyph, "€");
    }

    #[test]
    fn unknown_queries_return_nothing_and_limit_is_respected() {
        assert!(search_emojis(":zzzzqqq", 5).is_empty());
        assert!(search_emojis(":qzxwv", 5).is_empty());
        for limit in [1, 3, 7, 25] {
            assert!(search_emojis(":a", limit).len() <= limit);
            assert!(search_emojis(":face", limit).len() <= limit);
        }
    }
}
