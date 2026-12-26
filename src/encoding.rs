//! Encoding files: which glyph a character code names.
//!
//! A `.enc` file is PostScript: the encoding is an array of 256 glyph names,
//! either written out as a vector
//!
//! ```text
//! /TeXBase1Encoding [
//! /.notdef /dotaccent /fi /fl
//! ...
//! ] def
//! ```
//!
//! or built with `dup`:
//!
//! ```text
//! dup 0 /A put
//! ```
//!
//! A Type1 program carries an encoding of its own, but a TeX font is not
//! necessarily encoded the way its program is: the map line names the
//! encoding the document means, and the driver substitutes it.  Code 39 is
//! `quoteright` in the program's built-in encoding and `quotesingle` in
//! TeX's, and only the name decides which charstring is drawn.

/// A 256-slot encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Encoding {
    names: Vec<Option<Box<[u8]>>>,
}

impl Encoding {
    /// Read an encoding file.
    ///
    /// A file without a complete vector keeps the slots it did name; the
    /// rest stay empty, so a code it does not mention draws nothing rather
    /// than the wrong glyph.
    #[must_use]
    pub fn parse(data: &[u8]) -> Encoding {
        let text = String::from_utf8_lossy(data);
        let mut names: Vec<Option<Box<[u8]>>> = vec![None; 256];
        let tokens = tokens(&text);
        if tokens.iter().any(|token| token == "dup") {
            let mut at = 0;
            while at + 3 < tokens.len() {
                if tokens[at] == "dup" && tokens[at + 3] == "put" {
                    if let (Ok(code), Some(name)) =
                        (tokens[at + 1].parse::<usize>(), glyph(&tokens[at + 2]))
                    {
                        if let Some(slot) = names.get_mut(code) {
                            *slot = name;
                        }
                    }
                    at += 4;
                    continue;
                }
                at += 1;
            }
        } else if let Some(open) = tokens.iter().position(|token| token == "[") {
            let mut code = 0;
            for token in &tokens[open + 1..] {
                if token == "]" {
                    break;
                }
                if let Some(name) = glyph(token) {
                    if let Some(slot) = names.get_mut(code) {
                        *slot = name;
                    }
                    code += 1;
                }
            }
        }
        Encoding { names }
    }

    /// The glyph a code names, if it names one.
    #[must_use]
    pub fn name(&self, code: u8) -> Option<&[u8]> {
        self.names
            .get(usize::from(code))
            .and_then(|name| name.as_deref())
    }

    /// The table itself, for a font program that takes one.
    #[must_use]
    pub fn names(&self) -> &[Option<Box<[u8]>>] {
        &self.names
    }
}

/// A `/name` token, with `.notdef` read as "nothing here".
fn glyph(token: &str) -> Option<Option<Box<[u8]>>> {
    let name = token.strip_prefix('/')?;
    if name == ".notdef" {
        return Some(None);
    }
    Some(Some(name.as_bytes().into()))
}

/// The words of a PostScript file, with comments dropped and brackets kept.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = match line.find('%') {
            Some(at) => &line[..at],
            None => line,
        };
        for word in line.split_whitespace() {
            // A bracket glued to a name is still a bracket, on either side:
            // Latin Modern's `.enc` files write `/enclmtexnansi[`.
            let mut rest = word;
            while let Some(stripped) = rest.strip_prefix(['[', ']']) {
                out.push(rest[..1].to_string());
                rest = stripped;
            }
            let mut tail = rest;
            let mut closers = Vec::new();
            while let Some(stripped) = tail.strip_suffix(['[', ']']) {
                closers.push(tail[tail.len() - 1..].to_string());
                tail = stripped;
            }
            if !tail.is_empty() {
                out.push(tail.to_string());
            }
            for bracket in closers.iter().rev() {
                out.push(bracket.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::Encoding;

    #[test]
    fn a_vector_names_every_code_in_order() {
        let encoding = Encoding::parse(b"/TeXBase1Encoding [\n/A /B /.notdef /C\n] def\n");
        assert_eq!(encoding.name(0), Some(&b"A"[..]));
        assert_eq!(encoding.name(1), Some(&b"B"[..]));
        assert_eq!(encoding.name(2), None);
        assert_eq!(encoding.name(3), Some(&b"C"[..]));
        assert_eq!(encoding.name(4), None);
    }

    #[test]
    fn a_comment_does_not_name_a_glyph() {
        let encoding = Encoding::parse(b"% /A\n[ /B % /C\n /D ]\n");
        assert_eq!(encoding.name(0), Some(&b"B"[..]));
        assert_eq!(encoding.name(1), Some(&b"D"[..]));
    }

    #[test]
    fn dup_puts_a_name_at_its_code() {
        let encoding = Encoding::parse(b"/Encoding 256 array\ndup 65 /A put\ndup 66 /B put\n");
        assert_eq!(encoding.name(65), Some(&b"A"[..]));
        assert_eq!(encoding.name(66), Some(&b"B"[..]));
        assert_eq!(encoding.name(0), None);
    }
}
