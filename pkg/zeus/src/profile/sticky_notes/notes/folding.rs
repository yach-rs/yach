use markdown::{ParseOptions, mdast::Node, to_mdast};

/// Whether a note is displayed whole or as a complete-block excerpt.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NoteFold<'a> {
    Full,
    Folded(&'a str),
}

/// Select a safe excerpt using the same Markdown constructs as the text view.
pub(super) fn fold_note(markdown: &str) -> NoteFold<'_> {
    let mut options = ParseOptions::gfm();
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    fold_parsed(markdown, to_mdast(markdown, &options).ok().as_ref())
}

fn fold_parsed<'a>(markdown: &'a str, root: Option<&Node>) -> NoteFold<'a> {
    let Some(blocks) = root.and_then(Node::children) else {
        return NoteFold::Full;
    };
    if blocks.len() <= 2
        || blocks
            .iter()
            .any(|block| matches!(block, Node::Definition(_)))
    {
        return NoteFold::Full;
    }
    let Some(offset) = blocks[2].position().map(|position| position.start.offset) else {
        return NoteFold::Full;
    };
    checked_excerpt(markdown, offset)
}

fn checked_excerpt(markdown: &str, offset: usize) -> NoteFold<'_> {
    markdown
        .get(..offset)
        .map_or(NoteFold::Full, NoteFold::Folded)
}

#[cfg(test)]
mod tests {
    use markdown::{ParseOptions, mdast::Node, to_mdast};

    use super::{NoteFold, checked_excerpt, fold_note, fold_parsed};

    #[test]
    fn one_and_two_blocks_show_full() {
        assert_eq!(fold_note("One paragraph."), NoteFold::Full);
        assert_eq!(fold_note("One.\n\nTwo."), NoteFold::Full);
        assert_eq!(fold_note("```\ncode\n```"), NoteFold::Full);
    }

    #[test]
    fn three_blocks_fold_at_third_start() {
        assert_eq!(
            fold_note("# Heading\n\n- item\n\nLast"),
            NoteFold::Folded("# Heading\n\n- item\n\n")
        );
    }

    #[test]
    fn multi_paragraph_prose_preserves_complete_blocks() {
        assert_eq!(
            fold_note("First line\ncontinues.\n\nSecond paragraph.\n\nThird.\n\nFourth."),
            NoteFold::Folded("First line\ncontinues.\n\nSecond paragraph.\n\n")
        );
    }

    #[test]
    fn reference_definition_anywhere_forces_full() {
        assert_eq!(
            fold_note("[link][ref]\n\nSecond.\n\nThird.\n\n[ref]: https://example.com"),
            NoteFold::Full
        );
    }

    #[test]
    fn parse_failure_and_missing_position_show_full() {
        assert_eq!(fold_parsed("content", None), NoteFold::Full);
        let mut root = to_mdast("One\n\nTwo\n\nThree", &ParseOptions::gfm()).unwrap();
        let Node::Paragraph(paragraph) = &mut root.children_mut().unwrap()[2] else {
            panic!("expected a paragraph");
        };
        paragraph.position = None;
        assert_eq!(fold_parsed("One\n\nTwo\n\nThree", Some(&root)), NoteFold::Full);
    }

    #[test]
    fn multibyte_text_before_boundary_is_preserved() {
        assert_eq!(fold_note("é 🦊\n\n二\n\n三"), NoteFold::Folded("é 🦊\n\n二\n\n"));
    }

    #[test]
    fn invalid_offsets_show_full_without_panicking() {
        assert_eq!(checked_excerpt("é", 1), NoteFold::Full);
        assert_eq!(checked_excerpt("é", 3), NoteFold::Full);
        assert_eq!(checked_excerpt("é", 2), NoteFold::Folded("é"));
    }
}
