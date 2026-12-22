//! Extracts speakable prose from reply Markdown.

use markdown::{ParseOptions, mdast::Node, to_mdast};

/// Returns non-empty prose utterances for the given reply parts.
pub fn utterances(parts: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    for part in parts {
        if let Ok(root) = to_mdast(part, &ParseOptions::gfm()) {
            collect_blocks(&root, &mut result);
        }
    }
    result
}

fn collect_blocks(node: &Node, result: &mut Vec<String>) {
    match node {
        Node::Paragraph(_) | Node::Heading(_) => {
            let mut text = String::new();
            collect_inline(node, &mut text);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                result.push(text);
            }
        }
        Node::Root(_) | Node::Blockquote(_) | Node::List(_) | Node::ListItem(_) => {
            if let Some(children) = node.children() {
                for child in children {
                    collect_blocks(child, result);
                }
            }
        }
        _ => {}
    }
}

fn collect_inline(node: &Node, text: &mut String) {
    match node {
        Node::Text(value) => text.push_str(&value.value),
        Node::Break(_) => text.push(' '),
        Node::Paragraph(_)
        | Node::Heading(_)
        | Node::Emphasis(_)
        | Node::Strong(_)
        | Node::Delete(_)
        | Node::Link(_)
        | Node::LinkReference(_) => {
            if let Some(children) = node.children() {
                for child in children {
                    collect_inline(child, text);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::utterances;

    #[test]
    fn excludes_non_prose_from_mixed_reply() {
        let input = "Hello `secret` world.\n\n```rust\nfenced\n```\n\n    indented\n\n| hidden | cell |\n| --- | --- |\n| value | value |\n\n![image text](image.png)\n\n<div>markup</div>\n\nFinal **words**.";
        assert_eq!(utterances(&[input]), ["Hello world.", "Final words."]);
    }

    #[test]
    fn speaks_visible_link_and_emphasis_text() {
        assert_eq!(
            utterances(&["Read [the *useful* guide](https://example.com) and **enjoy**."]),
            ["Read the useful guide and enjoy."]
        );
    }

    #[test]
    fn empty_and_non_prose_only_parts_are_ineligible() {
        for input in [
            "",
            "  ",
            "`inline`",
            "```\ncode\n```",
            "    code",
            "![alt](x)",
            "| x |\n|---|\n| y |",
            "<div>raw</div>",
        ] {
            assert!(utterances(&[input]).is_empty(), "{input}");
        }
        assert!(utterances(&[]).is_empty());
    }

    #[test]
    fn splits_paragraphs_and_parts() {
        assert_eq!(
            utterances(&["First.\n\nSecond.", "Third."]),
            ["First.", "Second.", "Third."]
        );
    }
}
