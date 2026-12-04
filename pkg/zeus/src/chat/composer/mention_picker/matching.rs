//! Matching and token detection for the mention picker.

use std::ops::Range;

/// Finds a mention token ending at the byte-offset caret.
pub(super) fn mention_query(draft: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let before = draft.get(..caret)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |index| {
        index + before[index..].chars().next().map_or(0, char::len_utf8)
    });
    let token = &before[start..];
    let query = token.strip_prefix('@')?;
    Some((start..caret, query.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::mention_query;
    use hermes::rank_mention_matches;

    #[test]
    fn ranks_tiers_stably_and_uses_the_best_key() {
        let items = [
                vec!["a-b-c"],
            vec!["zabc"],
            vec!["abcde"],
            vec!["ABC"],
            vec!["abc again"],
            vec!["other", "abc"],
            vec!["nothing"],
        ];
        assert_eq!(
            rank_mention_matches(&items, "AbC", |item| [item.first().copied(), item.get(1).copied()]),
            vec![3, 5, 2, 4, 1, 0]
        );
    }

    #[test]
    fn matches_subsequence_across_spaces_and_empty_query_returns_all() {
        let items = ["PRD 1028", "different"];
        assert_eq!(rank_mention_matches(&items, "PRD1028", |item| [Some(*item)]), vec![0]);
        assert_eq!(rank_mention_matches(&items, "", |item| [Some(*item)]), vec![0, 1]);
    }

    #[test]
    fn detects_mentions_at_the_caret_using_byte_offsets() {
        let draft = "coordinate with @PRD1028 now";
        assert_eq!(mention_query(draft, 24), Some((16..24, "PRD1028".to_owned())));
        assert_eq!(mention_query("@hello", 3), Some((0..3, "he".to_owned())));
        assert_eq!(mention_query("@", 1), Some((0..1, String::new())));
        assert_eq!(mention_query("a@b", 3), None);
        assert_eq!(mention_query(draft, draft.len()), None);
        assert_eq!(mention_query("é @猫", 7), Some((3..7, "猫".to_owned())));
        assert_eq!(mention_query("é @猫", 5), None);
        assert_eq!(mention_query("@x", 3), None);
    }
}
