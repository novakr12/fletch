#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i32,
    pub indices: Vec<usize>,
}

const BASE_MATCH: i32 = 16;
const CONSECUTIVE_BONUS: i32 = 18;
const WORD_BOUNDARY_BONUS: i32 = 24;
const CAMEL_CASE_BONUS: i32 = 16;
const START_OF_TARGET_BONUS: i32 = 30;
const EXACT_MATCH_BONUS: i32 = 100;
const CASE_EXACT_BONUS: i32 = 2;
const GAP_PENALTY: i32 = 3;
const FIRST_GAP_PENALTY: i32 = 1;
const MAX_GAP_PENALTY: i32 = 18;

#[inline]
fn is_word_separator_byte(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'-' | b'_' | b'/' | b'\\' | b'.' | b':' | b'(' | b'[' | b'+'
    )
}

#[inline]
fn is_word_separator(c: char) -> bool {
    matches!(
        c,
        ' ' | '-' | '_' | '/' | '\\' | '.' | ':' | '(' | '[' | '+'
    )
}

/// Pre-prepared query that avoids repeating trimming/lowercasing across
/// thousands of candidates on each keystroke.
pub struct PreparedQuery {
    is_empty: bool,
    is_ascii: bool,
    orig_bytes: Vec<u8>,
    fold_bytes: Vec<u8>,
    q_chars: Vec<char>,
    q_fold: Vec<char>,
}

impl PreparedQuery {
    pub fn new(query: &str) -> Self {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Self {
                is_empty: true,
                is_ascii: true,
                orig_bytes: Vec::new(),
                fold_bytes: Vec::new(),
                q_chars: Vec::new(),
                q_fold: Vec::new(),
            };
        }

        if trimmed.is_ascii() {
            let orig_bytes = trimmed.as_bytes().to_vec();
            let fold_bytes: Vec<u8> = orig_bytes.iter().map(u8::to_ascii_lowercase).collect();
            return Self {
                is_empty: false,
                is_ascii: true,
                orig_bytes,
                fold_bytes,
                q_chars: Vec::new(),
                q_fold: Vec::new(),
            };
        }

        let q_chars: Vec<char> = trimmed.chars().collect();
        let q_lower: Vec<char> = q_chars.iter().flat_map(|c| c.to_lowercase()).collect();
        let q_fold: Vec<char> = if q_lower.len() == q_chars.len() {
            q_lower
        } else {
            q_chars
                .iter()
                .map(|c| c.to_lowercase().next().unwrap_or(*c))
                .collect()
        };
        Self {
            is_empty: false,
            is_ascii: false,
            orig_bytes: Vec::new(),
            fold_bytes: Vec::new(),
            q_chars,
            q_fold,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.is_empty
    }

    pub fn match_target(&self, target: &str) -> Option<FuzzyMatch> {
        self.match_target_inner(target, true)
    }

    pub fn score_only(&self, target: &str) -> Option<i32> {
        self.match_target_inner(target, false).map(|m| m.score)
    }

    fn match_target_inner(&self, target: &str, want_indices: bool) -> Option<FuzzyMatch> {
        if self.is_empty {
            return Some(FuzzyMatch {
                score: 0,
                indices: Vec::new(),
            });
        }
        if target.is_empty() {
            return None;
        }
        if self.is_ascii && target.is_ascii() {
            return match_ascii(
                &self.orig_bytes,
                &self.fold_bytes,
                target.as_bytes(),
                want_indices,
            );
        }
        if self.is_ascii {
            let q_chars: Vec<char> = self.orig_bytes.iter().map(|&b| b as char).collect();
            let q_fold: Vec<char> = self.fold_bytes.iter().map(|&b| b as char).collect();
            return match_unicode(&q_chars, &q_fold, target, want_indices);
        }
        match_unicode(&self.q_chars, &self.q_fold, target, want_indices)
    }

    pub fn score_fields(
        &self,
        primary: &str,
        secondary: &str,
        keywords: &[&str],
    ) -> Option<FuzzyMatch> {
        if self.is_empty {
            return Some(FuzzyMatch {
                score: 0,
                indices: Vec::new(),
            });
        }

        let mut best: Option<FuzzyMatch> = self.match_target_inner(primary, true);

        if let Some(sec_score) = self.score_only(secondary) {
            let weighted = (sec_score as f32 * 0.65).round() as i32;
            if best.as_ref().is_none_or(|b| weighted > b.score) {
                best = Some(FuzzyMatch {
                    score: weighted,
                    indices: Vec::new(),
                });
            }
        }

        for keyword in keywords {
            if let Some(kw_score) = self.score_only(keyword) {
                let weighted = (kw_score as f32 * 0.55).round() as i32;
                if best.as_ref().is_none_or(|b| weighted > b.score) {
                    best = Some(FuzzyMatch {
                        score: weighted,
                        indices: Vec::new(),
                    });
                }
            }
        }

        best
    }
}

/// Match `query` as a case-insensitive subsequence of `target`.
///
/// Returns `indices` as Unicode scalar (char) indices into `target`.
pub fn fuzzy_match(query: &str, target: &str) -> Option<FuzzyMatch> {
    PreparedQuery::new(query).match_target(target)
}

/// Score a query against primary text (1.0x), secondary text (0.65x), and keywords (0.55x).
///
/// Returned `indices` correspond only to `primary` (empty if secondary/keyword won).
pub fn score_fields(
    query: &str,
    primary: &str,
    secondary: &str,
    keywords: &[&str],
) -> Option<FuzzyMatch> {
    PreparedQuery::new(query).score_fields(primary, secondary, keywords)
}

fn match_ascii(
    q_orig: &[u8],
    q_fold: &[u8],
    t_bytes: &[u8],
    want_indices: bool,
) -> Option<FuzzyMatch> {
    if q_fold.len() > t_bytes.len() {
        return None;
    }

    // Feasibility check + zero-alloc right-to-left max_pos for short queries.
    let mut check_idx = 0usize;
    for &qc in q_fold {
        let pos = t_bytes[check_idx..]
            .iter()
            .position(|&tb| tb.to_ascii_lowercase() == qc)?;
        check_idx += pos + 1;
    }

    let q_len = q_fold.len();
    let mut max_pos_stack = [0usize; 64];
    let mut max_pos_heap;
    let max_pos: &mut [usize] = if q_len <= max_pos_stack.len() {
        &mut max_pos_stack[..q_len]
    } else {
        max_pos_heap = vec![0usize; q_len];
        &mut max_pos_heap[..]
    };

    let mut rev_idx = t_bytes.len();
    for qi in (0..q_len).rev() {
        let qc = q_fold[qi];
        let pos = t_bytes[..rev_idx]
            .iter()
            .rposition(|&tb| tb.to_ascii_lowercase() == qc)?;
        max_pos[qi] = pos;
        rev_idx = pos;
    }

    let mut best_score = i32::MIN;
    let mut best_indices: Vec<usize> = Vec::new();
    let mut scratch_indices = if want_indices {
        Vec::with_capacity(q_len)
    } else {
        Vec::new()
    };

    let first = q_fold[0];
    let mut candidates_checked = 0usize;

    for start in 0..=max_pos[0] {
        if t_bytes[start].to_ascii_lowercase() != first {
            continue;
        }
        let is_boundary = start == 0
            || is_word_separator_byte(t_bytes[start - 1])
            || (t_bytes[start - 1].is_ascii_lowercase() && t_bytes[start].is_ascii_uppercase());
        if candidates_checked >= 6 && !is_boundary {
            continue;
        }

        if let Some(score) = score_ascii_from_start(
            start,
            q_orig,
            q_fold,
            t_bytes,
            max_pos,
            want_indices.then_some(&mut scratch_indices),
        ) {
            candidates_checked += 1;
            if score > best_score {
                best_score = score;
                if want_indices {
                    best_indices.clear();
                    best_indices.extend_from_slice(&scratch_indices);
                }
            }
        }
        if candidates_checked >= 16 {
            break;
        }
    }

    if best_score == i32::MIN {
        return None;
    }
    if q_len == t_bytes.len()
        && q_fold
            .iter()
            .zip(t_bytes.iter())
            .all(|(&qc, &tb)| qc == tb.to_ascii_lowercase())
    {
        best_score += EXACT_MATCH_BONUS;
    }

    Some(FuzzyMatch {
        score: best_score,
        indices: best_indices,
    })
}

fn score_ascii_from_start(
    start: usize,
    q_orig: &[u8],
    q_fold: &[u8],
    t_bytes: &[u8],
    max_pos: &[usize],
    mut indices: Option<&mut Vec<usize>>,
) -> Option<i32> {
    if let Some(buf) = indices.as_deref_mut() {
        buf.clear();
    }
    let mut score = 0i32;
    let mut t_idx = start;
    let mut prev_match: Option<usize> = None;

    for (q_i, (&qc_orig, &qc)) in q_orig.iter().zip(q_fold.iter()).enumerate() {
        let mut found = None;
        let mut best_pos_bonus = i32::MIN;

        if q_i == 0 {
            found = Some(start);
        } else {
            let limit = max_pos[q_i];
            for pos in t_idx..=limit {
                let tb = t_bytes[pos];
                if tb.to_ascii_lowercase() != qc {
                    continue;
                }
                let offset = pos - t_idx;
                let consecutive = prev_match == Some(pos.saturating_sub(1));
                let boundary = pos > 0
                    && (is_word_separator_byte(t_bytes[pos - 1])
                        || (t_bytes[pos - 1].is_ascii_lowercase() && tb.is_ascii_uppercase()));
                let pos_bonus = if consecutive {
                    40
                } else if boundary {
                    25
                } else {
                    0
                } - (offset as i32).min(20);
                if pos_bonus > best_pos_bonus {
                    best_pos_bonus = pos_bonus;
                    found = Some(pos);
                }
                if consecutive {
                    break;
                }
            }
        }

        let pos = found?;
        score += BASE_MATCH;

        if t_bytes[pos] == qc_orig {
            score += CASE_EXACT_BONUS;
        }
        if pos == 0 {
            score += START_OF_TARGET_BONUS;
        } else {
            let prev = t_bytes[pos - 1];
            if is_word_separator_byte(prev) {
                score += WORD_BOUNDARY_BONUS;
            } else if prev.is_ascii_lowercase() && t_bytes[pos].is_ascii_uppercase() {
                score += CAMEL_CASE_BONUS;
            }
        }

        if let Some(pm) = prev_match {
            let gap = pos.saturating_sub(pm + 1) as i32;
            if gap == 0 {
                score += CONSECUTIVE_BONUS;
            } else {
                score -= (gap * GAP_PENALTY).min(MAX_GAP_PENALTY);
            }
        } else if pos > 0 {
            score -= (pos as i32 * FIRST_GAP_PENALTY).min(MAX_GAP_PENALTY);
        }

        if let Some(buf) = indices.as_deref_mut() {
            buf.push(pos);
        }
        prev_match = Some(pos);
        t_idx = pos + 1;
    }

    let extra = t_bytes.len().saturating_sub(q_orig.len()) as i32;
    score -= (extra / 2).min(24);
    Some(score)
}

fn match_unicode(
    q_chars: &[char],
    q_fold: &[char],
    target: &str,
    want_indices: bool,
) -> Option<FuzzyMatch> {
    let t_chars: Vec<char> = target.chars().collect();
    if t_chars.is_empty() || q_chars.len() > t_chars.len() {
        return None;
    }

    let t_lower: Vec<char> = t_chars.iter().flat_map(|c| c.to_lowercase()).collect();
    let t_fold: Vec<char> = if t_lower.len() == t_chars.len() {
        t_lower
    } else {
        t_chars
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect()
    };

    // Feasibility check + rightmost valid index per query char.
    let mut check_idx = 0usize;
    for &qc in q_fold {
        let pos = t_fold[check_idx..].iter().position(|&tc| tc == qc)?;
        check_idx += pos + 1;
    }

    let mut max_pos = vec![0usize; q_fold.len()];
    let mut rev_idx = t_fold.len();
    for qi in (0..q_fold.len()).rev() {
        let qc = q_fold[qi];
        let pos = t_fold[..rev_idx].iter().rposition(|&tc| tc == qc)?;
        max_pos[qi] = pos;
        rev_idx = pos;
    }

    let mut best: Option<FuzzyMatch> = None;
    let first = q_fold[0];
    let mut candidates_checked = 0usize;

    for start in 0..=max_pos[0] {
        if t_fold[start] != first {
            continue;
        }
        let is_boundary = start == 0
            || is_word_separator(t_chars[start - 1])
            || (t_chars[start - 1].is_lowercase() && t_chars[start].is_uppercase());
        if candidates_checked >= 6 && !is_boundary {
            continue;
        }

        if let Some(candidate) = score_from_start(
            start,
            q_chars,
            q_fold,
            &t_chars,
            &t_fold,
            &max_pos,
            want_indices,
        ) {
            candidates_checked += 1;
            let replace = match &best {
                None => true,
                Some(prev) => candidate.score > prev.score,
            };
            if replace {
                best = Some(candidate);
            }
        }
        if candidates_checked >= 16 {
            break;
        }
    }

    if let Some(ref mut matched) = best
        && q_fold.len() == t_fold.len()
        && q_fold == t_fold.as_slice()
    {
        matched.score += EXACT_MATCH_BONUS;
    }

    best
}

fn score_from_start(
    start: usize,
    q_chars: &[char],
    q_fold: &[char],
    t_chars: &[char],
    t_fold: &[char],
    max_pos: &[usize],
    want_indices: bool,
) -> Option<FuzzyMatch> {
    let mut indices = if want_indices {
        Vec::with_capacity(q_fold.len())
    } else {
        Vec::new()
    };
    let mut score = 0i32;
    let mut t_idx = start;
    let mut prev_match: Option<usize> = None;

    for (q_i, (&qc_orig, &qc)) in q_chars.iter().zip(q_fold.iter()).enumerate() {
        let mut found = None;
        let mut best_pos_bonus = i32::MIN;

        if q_i == 0 {
            found = Some(start);
        } else {
            let search_start = t_idx;
            let limit = max_pos[q_i];
            for pos in search_start..=limit {
                if t_fold[pos] != qc {
                    continue;
                }
                let offset = pos - search_start;
                let consecutive = prev_match == Some(pos.saturating_sub(1));
                let boundary = pos > 0
                    && (is_word_separator(t_chars[pos - 1])
                        || (t_chars[pos - 1].is_lowercase() && t_chars[pos].is_uppercase()));
                let pos_bonus = if consecutive {
                    40
                } else if boundary {
                    25
                } else {
                    0
                } - (offset as i32).min(20);
                if pos_bonus > best_pos_bonus {
                    best_pos_bonus = pos_bonus;
                    found = Some(pos);
                }
                if consecutive {
                    break;
                }
            }
        }

        let pos = found?;
        score += BASE_MATCH;

        if t_chars[pos] == qc_orig {
            score += CASE_EXACT_BONUS;
        }

        if pos == 0 {
            score += START_OF_TARGET_BONUS;
        } else {
            let prev_char = t_chars[pos - 1];
            if is_word_separator(prev_char) {
                score += WORD_BOUNDARY_BONUS;
            } else if prev_char.is_lowercase() && t_chars[pos].is_uppercase() {
                score += CAMEL_CASE_BONUS;
            }
        }

        if let Some(pm) = prev_match {
            let gap = pos.saturating_sub(pm + 1) as i32;
            if gap == 0 {
                score += CONSECUTIVE_BONUS;
            } else {
                score -= (gap * GAP_PENALTY).min(MAX_GAP_PENALTY);
            }
        } else if pos > 0 {
            score -= (pos as i32 * FIRST_GAP_PENALTY).min(MAX_GAP_PENALTY);
        }

        if want_indices {
            indices.push(pos);
        }
        prev_match = Some(pos);
        t_idx = pos + 1;
    }

    let extra = (t_chars.len().saturating_sub(q_chars.len())) as i32;
    score -= (extra / 2).min(24);

    Some(FuzzyMatch { score, indices })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_matches_with_zero_score() {
        assert_eq!(
            fuzzy_match("   ", "Firefox"),
            Some(FuzzyMatch {
                score: 0,
                indices: vec![]
            })
        );
    }

    #[test]
    fn prefix_and_exact_beat_loose_subsequence() {
        let exact = fuzzy_match("code", "Code").expect("exact match");
        let prefix = fuzzy_match("code", "Codecs").expect("prefix match");
        let loose = fuzzy_match("code", "Cloud Node Editor").expect("loose match");
        assert!(exact.score > prefix.score);
        assert!(prefix.score > loose.score);
    }

    #[test]
    fn word_boundary_and_camelcase_preferred() {
        let boundary = fuzzy_match("vs", "Visual Studio").expect("boundary match");
        let middle = fuzzy_match("vs", "Cavs").expect("mid match");
        assert!(boundary.score > middle.score);
        assert_eq!(boundary.indices, vec![0, 7]);

        let camel = fuzzy_match("fc", "fileChooser").expect("camel match");
        assert_eq!(camel.indices, vec![0, 4]);
    }

    #[test]
    fn does_not_jump_past_last_valid_completion() {
        let m1 = fuzzy_match("abc", "axbc /b y").expect("must still match abc");
        assert_eq!(m1.indices, vec![0, 2, 3]);
        let m2 = fuzzy_match("cnf", "myconf/n_x").expect("must still match cnf");
        assert_eq!(m2.indices, vec![2, 4, 5]);
    }

    #[test]
    fn unicode_indices_are_char_offsets() {
        let m = fuzzy_match("é", "Café").expect("unicode match");
        assert_eq!(m.indices, vec![3]);
        assert!(fuzzy_match("xyz", "Café").is_none());
    }

    #[test]
    fn score_fields_weights_primary_over_secondary_and_keywords() {
        let primary = score_fields("term", "Terminal", "Shell app", &["console"]).expect("primary");
        let secondary = score_fields("term", "Kitty", "Terminal emulator", &["gpu"]).expect("sec");
        let keyword = score_fields("term", "WezTerm", "GPU app", &["terminal"]).expect("kw");
        assert!(primary.score > secondary.score);
        assert!(!primary.indices.is_empty());
        assert!(secondary.indices.is_empty());
        assert!(keyword.score > 0);
    }
}
