//! Font map files: which program a TeX font name is drawn from.
//!
//! A `.map` line is
//!
//! ```text
//! ecrm1000 SFRM1000 "T1Encoding ReEncodeFont" <8r.enc <sfrm1000.pfb
//! ```
//!
//! -- the TeX name, flags the driver may need, and the files.  The driver
//! reads the TeX name from the DVI's `fnt_def` and has to turn it into a
//! program, which the name alone does not give: `ecrm1000` is
//! `sfrm1000.pfb`, and the encoding is `8r.enc` rather than the one the
//! program carries.
//!
//! Only what a reader needs is kept: the file, and the encoding when the
//! line names one.  The flags are for the PDF driver (font expansion, fake
//! slanting) and are not read here.

/// One line: the program a TeX font name is drawn from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The program file, as the line writes it (`cmr10.pfb`).
    pub file: String,
    /// The encoding file the line names (`8r.enc`), if it names one.
    pub encoding: Option<String>,
}

/// The entries of one or more map files, in the order they were read.
#[derive(Clone, Debug, Default)]
pub struct Map {
    entries: Vec<(String, Entry)>,
}

impl Map {
    /// An empty map.
    #[must_use]
    pub fn new() -> Map {
        Map::default()
    }

    /// Add the lines of a map file.
    ///
    /// A later line for the same name replaces an earlier one, which is what
    /// `\pdfmapfile` and the driver's search order both do.
    pub fn parse(&mut self, text: &str) {
        for line in text.lines() {
            if let Some((name, entry)) = parse_line(line) {
                self.insert(name, entry);
            }
        }
    }

    /// Add one entry, replacing any earlier one for the same name.
    pub fn insert(&mut self, name: String, entry: Entry) {
        if let Some(existing) = self.entries.iter_mut().find(|(n, _)| *n == name) {
            existing.1 = entry;
        } else {
            self.entries.push((name, entry));
        }
    }

    /// The entry for a TeX font name.
    #[must_use]
    pub fn get(&self, name: &[u8]) -> Option<&Entry> {
        let name = std::str::from_utf8(name).ok()?;
        self.entries
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, entry)| entry)
    }

    /// How many names the map knows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// One line, or `None` for a comment or a line without a file.
fn parse_line(line: &str) -> Option<(String, Entry)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('%') || line.starts_with('#') {
        return None;
    }
    let tokens = tokens(line);
    let name = tokens.first()?.clone();
    let mut file = None;
    let mut encoding = None;
    for token in &tokens[1..] {
        let Some(rest) = token.strip_prefix('<') else {
            continue;
        };
        // `<<name` is the program's own encoding, so there is nothing to
        // load -- but it still names the program.
        if let Some(name) = rest.strip_prefix('<') {
            if !name.ends_with(".enc") {
                file = Some(name.to_string());
            }
            continue;
        }
        if rest.ends_with(".enc") {
            encoding = Some(rest.to_string());
        } else {
            file = Some(rest.to_string());
        }
    }
    Some((
        name,
        Entry {
            file: file?,
            encoding,
        },
    ))
}

/// The whitespace-separated words of a line, with quoted strings kept whole.
fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{parse_line, Map};

    #[test]
    fn a_line_names_a_file() {
        let (name, entry) = parse_line("cmr10 CMR10 <cmr10.pfb").expect("a line");
        assert_eq!(name, "cmr10");
        assert_eq!(entry.file, "cmr10.pfb");
        assert_eq!(entry.encoding, None);
    }

    #[test]
    fn a_line_may_name_an_encoding_before_the_file() {
        let (name, entry) =
            parse_line(r#"ecrm1000 SFRM1000 "T1Encoding ReEncodeFont" <8r.enc <sfrm1000.pfb"#)
                .expect("a line");
        assert_eq!(name, "ecrm1000");
        assert_eq!(entry.file, "sfrm1000.pfb");
        assert_eq!(entry.encoding.as_deref(), Some("8r.enc"));
    }

    #[test]
    fn a_double_angle_means_the_programs_own_encoding() {
        let (_, entry) = parse_line("cmr10 CMR10 <<cmr10.pfb").expect("a line");
        assert_eq!(entry.encoding, None);
    }

    #[test]
    fn a_later_line_replaces_an_earlier_one() {
        let mut map = Map::new();
        map.parse("cmr10 CMR10 <one.pfb\n% a comment\ncmr10 CMR10 <two.pfb\n");
        assert_eq!(map.len(), 1);
        assert_eq!(map.get(b"cmr10").expect("an entry").file, "two.pfb");
    }
}
