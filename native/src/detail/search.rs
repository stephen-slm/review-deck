//! Literal in-diff search, from Peeker's `search.rs`.

use std::ops::Range;

pub struct LiteralSearch {
    needle: String,
    match_case: bool,
}

impl LiteralSearch {
    pub fn new(needle: &str, match_case: bool) -> Self {
        Self {
            needle: if match_case {
                needle.to_owned()
            } else {
                needle.to_lowercase()
            },
            match_case,
        }
    }

    /// Non-overlapping matches as byte ranges of `haystack`.
    pub fn find(&self, haystack: &str) -> Vec<Range<usize>> {
        if self.needle.is_empty() {
            return vec![];
        }
        if self.match_case {
            return haystack
                .match_indices(&self.needle)
                .map(|(start, text)| start..start + text.len())
                .collect();
        }
        if haystack.is_ascii() {
            return haystack
                .to_ascii_lowercase()
                .match_indices(&self.needle)
                .map(|(start, text)| start..start + text.len())
                .collect();
        }
        // Only expanding Unicode folds need a mapping back to original byte coordinates.
        let mut folded = String::with_capacity(haystack.len());
        let mut offsets = Vec::with_capacity(haystack.len());
        for (index, ch) in haystack.char_indices() {
            for lower in ch.to_lowercase() {
                let start = folded.len();
                folded.push(lower);
                offsets.extend(std::iter::repeat_n(
                    (index, index + ch.len_utf8()),
                    folded.len() - start,
                ));
            }
        }
        folded
            .match_indices(&self.needle)
            .map(|(start, text)| offsets[start].0..offsets[start + text.len() - 1].1)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn matching_is_non_overlapping_and_respects_case_and_unicode_folds() {
        assert_eq!(
            LiteralSearch::new("quote", false).find("Quote QUOTE quote"),
            [0..5, 6..11, 12..17]
        );
        assert_eq!(
            LiteralSearch::new("Quote", true).find("Quote QUOTE quote"),
            vec![0..5]
        );
        assert_eq!(LiteralSearch::new("aa", false).find("aaaaa"), [0..2, 2..4]);
        assert!(LiteralSearch::new("", false).find("anything").is_empty());
        assert_eq!(
            LiteralSearch::new("İs", false).find("\tİSTANBUL"),
            vec![1..4]
        );
    }
}
