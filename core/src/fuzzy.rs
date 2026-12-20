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

fn is_word_separator(c: char) -> bool {
    matches!(
        c,
        ' ' | '-' | '_' | '/' | '\\' | '.' | ':' | '(' | '[' | '+'
    )
}

/// Match `query` as a case-insensitive subsequence of `target`.
///
/// Returns `indices` as Unicode scalar (char) indices into `target`.
pub fn fuzzy_match(query: &str, target: &str) -> Option<FuzzyMatch> {
    let q_chars: Vec<char> = query.trim().chars().collect();
    if q_chars.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            indices: Vec::new(),
        });
    }

    let t_chars: Vec<char> = target.chars().collect();
    if t_chars.is_empty() || q_chars.len() > t_chars.len() {
        return None;
    }

    let q_lower: Vec<char> = q_chars.iter().flat_map(|c| c.to_lowercase()).collect();
    let t_lower: Vec<char> = t_chars.iter().flat_map(|c| c.to_lowercase()).collect();
    // If lowercase expansion changes length (rare Unicode case folding), fall back
    // cleanly to per-char lowercase comparison using the first lowered char.
    let q_fold: Vec<char> = if q_lower.len() == q_chars.len() {
        q_lower
    } else {
        q_chars
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect()
    };
    let t_fold: Vec<char> = if t_lower.len() == t_chars.len() {
        t_lower
    } else {
        t_chars
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect()
    };

    // Quick feasibility check.
    let mut check_idx = 0usize;
    for &qc in &q_fold {
        let pos = t_fold[check_idx..].iter().position(|&tc| tc == qc)?;
        check_idx += pos + 1;
    }

    // Try matching starting from each occurrence of the first query char (preferring
    // boundaries / earliest position) and keep the best-scoring alignment.
    let mut best: Option<FuzzyMatch> = None;
    let first = q_fold[0];
    let mut candidates_checked = 0usize;

    for start in 0..t_fold.len() {
        if t_fold[start] != first {
            continue;
        }
        let is_boundary = start == 0
            || is_word_separator(t_chars[start - 1])
            || (t_chars[start - 1].is_lowercase() && t_chars[start].is_uppercase());
        if candidates_checked >= 6 && !is_boundary {
            continue;
        }
        if t_fold.len() - start < q_fold.len() {
            break;
        }

        if let Some(candidate) = score_from_start(start, &q_chars, &q_fold, &t_chars, &t_fold) {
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
        && q_fold == t_fold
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
) -> Option<FuzzyMatch> {
    let mut indices = Vec::with_capacity(q_fold.len());
    let mut score = 0i32;
    let mut t_idx = start;
    let mut prev_match: Option<usize> = None;

    for (q_i, (&qc_orig, &qc)) in q_chars.iter().zip(q_fold.iter()).enumerate() {
        let mut found = None;
        let mut best_pos_bonus = i32::MIN;

        if q_i == 0 {
            found = Some(start);
        } else {
            // Look ahead for a boundary/consecutive match if a greedy match isn't adjacent.
            let search_start = t_idx;
            for (offset, &tc) in t_fold[search_start..].iter().enumerate() {
                if tc != qc {
                    continue;
                }
                let pos = search_start + offset;
                if t_fold.len() - pos < q_fold.len() - q_i {
                    break;
                }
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

        indices.push(pos);
        prev_match = Some(pos);
        t_idx = pos + 1;
    }

    // Gentle length penalty so shorter targets win ties.
    let extra = (t_chars.len().saturating_sub(q_chars.len())) as i32;
    score -= (extra / 2).min(24);

    Some(FuzzyMatch { score, indices })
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
    if query.trim().is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            indices: Vec::new(),
        });
    }

    let mut best: Option<FuzzyMatch> = fuzzy_match(query, primary);

    if let Some(sec) = fuzzy_match(query, secondary) {
        let weighted = (sec.score as f32 * 0.65).round() as i32;
        if best.as_ref().is_none_or(|b| weighted > b.score) {
            best = Some(FuzzyMatch {
                score: weighted,
                indices: Vec::new(),
            });
        }
    }

    for keyword in keywords {
        if let Some(kw) = fuzzy_match(query, keyword) {
            let weighted = (kw.score as f32 * 0.55).round() as i32;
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
