//! Placeholders a plugin writes into its display text for the client to fill in.

/// A `{{name argument}}` marker the client replaces with something it draws itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placeholder<'a> {
    /// The user's allowance state for one `provider/model`.
    Allowance { model: &'a str },
}

/// One run of plugin display text, in source order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Placeholder(Placeholder<'a>),
}

impl<'a> Placeholder<'a> {
    /// Unknown names and wrong argument counts are not placeholders; they stay visible as written.
    fn parse(inner: &'a str) -> Option<Self> {
        let mut words = inner.split_whitespace();
        match (words.next()?, words.next(), words.next()) {
            ("allowance", Some(model), None) => Some(Self::Allowance { model }),
            _ => None,
        }
    }
}

/// Splits display text at its recognized placeholders.
pub fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let (mut literal, mut scan) = (0, 0);
    while let Some(open) = text[scan..].find("{{").map(|at| scan + at) {
        let Some(close) = text[open + 2..].find("}}").map(|at| open + 2 + at) else {
            break;
        };
        scan = close + 2;
        if let Some(placeholder) = Placeholder::parse(&text[open + 2..close]) {
            if literal < open {
                pieces.push(Piece::Text(&text[literal..open]));
            }
            pieces.push(Piece::Placeholder(placeholder));
            literal = scan;
        }
    }
    if literal < text.len() {
        pieces.push(Piece::Text(&text[literal..]));
    }
    pieces
}

/// The text alone, for clients and labels that draw no placeholders.
pub fn plain(text: &str) -> String {
    pieces(text)
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Text(text) => Some(text.trim()).filter(|text| !text.is_empty()),
            Piece::Placeholder(_) => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::{Piece, Placeholder, pieces, plain};

    #[test]
    fn recognized_placeholders_split_text_in_order() {
        assert_eq!(
            pieces("{{allowance a/b}} Heavy {{ allowance  c/d:1 }}"),
            [
                Piece::Placeholder(Placeholder::Allowance { model: "a/b" }),
                Piece::Text(" Heavy "),
                Piece::Placeholder(Placeholder::Allowance { model: "c/d:1" }),
            ]
        );
        assert_eq!(pieces("Heavy"), [Piece::Text("Heavy")]);
        assert!(pieces("").is_empty());
    }

    #[test]
    fn unrecognized_markers_stay_as_written() {
        for text in [
            "{{other a/b}}",
            "{{allowance}}",
            "{{allowance a b}}",
            "{{}}",
            "{{allowance a/b",
            "a }} b",
        ] {
            assert_eq!(pieces(text), [Piece::Text(text)]);
        }
        assert_eq!(
            pieces("{{other}} x {{allowance a/b}}"),
            [
                Piece::Text("{{other}} x "),
                Piece::Placeholder(Placeholder::Allowance { model: "a/b" }),
            ]
        );
    }

    #[test]
    fn plain_text_drops_placeholders_and_their_spacing() {
        assert_eq!(plain("Heavy {{allowance a/b}}"), "Heavy");
        assert_eq!(plain("{{allowance a/b}} Heavy {{allowance c/d}} Fast"), "Heavy Fast");
        assert_eq!(plain("{{other}}"), "{{other}}");
    }
}
