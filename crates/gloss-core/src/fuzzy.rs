//! Pure-Rust fuzzy matching utilities backed by `nucleo-matcher`.

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Result of a successful fuzzy match against a candidate haystack string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    /// Higher scores indicate tighter, better-aligned matches.
    pub score: u32,
    /// Sorted, deduplicated Unicode scalar (`char`) indices into the haystack for highlighting.
    pub indices: Vec<u32>,
}

/// Matches a whitespace-delimited multi-term `query` against `haystack` using fuzzy matching.
///
/// - Empty or whitespace-only queries match any haystack with `score == 0` and empty `indices`.
/// - Multi-term queries use AND semantics: every whitespace-separated term must match `haystack`.
/// - Returned `indices` are sorted, deduplicated Unicode scalar (`char`) offsets into `haystack`.
#[must_use]
pub fn fuzzy_match_query(query: &str, haystack: &str) -> Option<FuzzyMatch> {
    if query.trim().is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            indices: Vec::new(),
        });
    }

    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut utf32_buf = Vec::new();
    let haystack_utf32 = Utf32Str::new(haystack, &mut utf32_buf);

    let mut total_score: u32 = 0;
    let mut indices = Vec::new();

    for term in query.split_whitespace() {
        let pattern = Pattern::new(
            term,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        let term_score = pattern.indices(haystack_utf32, &mut matcher, &mut indices)?;
        total_score = total_score.saturating_add(term_score);
    }

    indices.sort_unstable();
    indices.dedup();

    Some(FuzzyMatch {
        score: total_score,
        indices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars_at_indices(s: &str, indices: &[u32]) -> String {
        let chars: Vec<char> = s.chars().collect();
        indices
            .iter()
            .map(|&idx| chars[idx as usize])
            .collect::<String>()
    }

    #[test]
    fn empty_and_whitespace_queries_match_with_zero_score() {
        assert_eq!(
            fuzzy_match_query("", "GlossGraph"),
            Some(FuzzyMatch {
                score: 0,
                indices: Vec::new(),
            })
        );
        assert_eq!(
            fuzzy_match_query("   \t\n  ", "GlossGraph"),
            Some(FuzzyMatch {
                score: 0,
                indices: Vec::new(),
            })
        );
        assert_eq!(
            fuzzy_match_query("", ""),
            Some(FuzzyMatch {
                score: 0,
                indices: Vec::new(),
            })
        );
    }

    #[test]
    fn ascii_exact_and_skip_char_fuzzy_match_with_valid_indices() {
        let haystack = "GlossGraph";
        let m = fuzzy_match_query("ggr", haystack).expect("skip-char ASCII query should match");
        assert!(m.score > 0);
        assert!(!m.indices.is_empty());
        assert!(m.indices.windows(2).all(|w| w[0] < w[1]));
        let matched = chars_at_indices(haystack, &m.indices).to_ascii_lowercase();
        assert_eq!(matched, "ggr");
    }

    #[test]
    fn cjk_fuzzy_match_with_valid_char_indices() {
        let haystack = "系统架构设计文档";
        let full = fuzzy_match_query("架构文档", haystack).expect("CJK query should match");
        assert!(full.score > 0);
        assert!(full.indices.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(chars_at_indices(haystack, &full.indices), "架构文档");

        let skip = fuzzy_match_query("架文", haystack).expect("CJK skip-char query should match");
        assert!(skip.score > 0);
        assert_eq!(skip.indices, vec![2, 6]);
        assert_eq!(chars_at_indices(haystack, &skip.indices), "架文");
    }

    #[test]
    fn multi_word_and_matching_merges_and_dedups_indices() {
        let haystack = "Pure Rust PDF Reader";
        let m = fuzzy_match_query("rust pdf", haystack)
            .expect("multi-word AND query should match when all terms exist");
        assert!(m.score > 0);
        assert!(m.indices.windows(2).all(|w| w[0] < w[1]));
        let matched = chars_at_indices(haystack, &m.indices).to_ascii_lowercase();
        assert_eq!(matched, "rustpdf");

        // Overlapping terms should produce deduplicated sorted indices.
        let dup = fuzzy_match_query("rust rust", haystack).expect("repeated term should match");
        assert!(dup.indices.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(
            chars_at_indices(haystack, &dup.indices).to_ascii_lowercase(),
            "rust"
        );

        // Missing any term must fail AND matching.
        assert_eq!(fuzzy_match_query("rust epub", haystack), None);
    }

    #[test]
    fn non_matching_queries_return_none() {
        assert_eq!(fuzzy_match_query("xyz", "GlossGraph"), None);
        assert_eq!(fuzzy_match_query("abc", ""), None);
        assert_eq!(fuzzy_match_query("架构", "Pure Rust PDF"), None);
    }

    #[test]
    fn tighter_match_scores_higher_than_loose_match() {
        let exact = fuzzy_match_query("pdf", "pdf").expect("exact match");
        let contiguous = fuzzy_match_query("pdf", "Pure Rust PDF Reader").expect("contiguous");
        let scattered =
            fuzzy_match_query("pdf", "Project Design Framework").expect("scattered initials");
        let very_loose = fuzzy_match_query("pdf", "p---x---d---y---f").expect("very loose");

        assert!(exact.score >= contiguous.score);
        assert!(contiguous.score > very_loose.score);
        assert!(scattered.score > very_loose.score);
    }
}
