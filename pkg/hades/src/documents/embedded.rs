/// One document in the build's immutable engineering corpus.
pub(super) struct Entry {
    pub(super) uri: &'static str,
    pub(super) name: &'static str,
    pub(super) text: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/embedded_docs.rs"));

/// Returns the entire corpus in path order.
pub(super) fn inventory() -> &'static [Entry] {
    INVENTORY
}

/// Finds a document by its exact resource URI.
pub(super) fn lookup(uri: &str) -> Option<&'static Entry> {
    INVENTORY.iter().find(|entry| entry.uri == uri)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::lookup;

    #[test]
    fn turso_guide_is_embedded_without_frontmatter() {
        let entry = lookup("yach-docs://engineering/guides/turso-transactions.md").unwrap();
        assert_eq!(entry.name, "engineering/guides/turso-transactions.md");
        assert!(!entry.text.starts_with("---"));
        assert!(
            !entry
                .text
                .lines()
                .any(|line| line.starts_with("description:"))
        );
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/engineering/guides/turso-transactions.md");
        let text = fs::read_to_string(path).unwrap();
        let heading = text
            .find("# Turso Transactions\n")
            .expect("Turso guide heading missing");
        assert_eq!(entry.text, &text[heading..]);
        assert!(lookup("yach-docs://engineering/missing.md").is_none());
    }
}
