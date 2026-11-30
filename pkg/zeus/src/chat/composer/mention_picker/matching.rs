//! Matching and token detection for the mention picker.

use std::ops::Range;

/// Returns matching item indices in stable best-match order.
pub(super) fn rank_matches<T>(items: &[T], query: &str, keys: impl Fn(&T) -> Vec<String>) -> Vec<usize> {
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let query = query.to_lowercase();
    let mut matches: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            keys(item)
                .iter()
                .filter_map(|key| match_tier(&key.to_lowercase(), &query))
                .min()
                .map(|tier| (tier, index))
        })
        .collect();
    matches.sort_by_key(|(tier, _)| *tier);
    matches.into_iter().map(|(_, index)| index).collect()
}

fn match_tier(key: &str, query: &str) -> Option<u8> {
    if key == query {
        Some(0)
    } else if key.starts_with(query) {
        Some(1)
    } else if key.contains(query) {
        Some(2)
    } else {
        let mut chars = key.chars();
        query
            .chars()
            .all(|wanted| chars.by_ref().any(|ch| ch == wanted))
            .then_some(3)
    }
}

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
    use super::{mention_query, rank_matches};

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
            rank_matches(&items, "AbC", |item| item.iter().map(ToString::to_string).collect()),
            vec![3, 5, 2, 4, 1, 0]
        );
    }

    #[test]
    fn matches_subsequence_across_spaces_and_empty_query_returns_all() {
        let items = ["PRD 1028", "different"];
        let keys = |item: &&str| vec![(*item).to_owned()];
        assert_eq!(rank_matches(&items, "PRD1028", keys), vec![0]);
        assert_eq!(rank_matches(&items, "", keys), vec![0, 1]);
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
