//! TFM metrics: the file a font command reads.
//!
//! A TFM file is a sequence of big-endian 16-bit size fields followed by
//! four-byte words: the header, the character information, and the metric
//! arrays.  read_font_info (tex.web:10940) is the reference; the checks it
//! makes are made here, because TeX promises that nothing it reads later has
//! to be checked again.
//!
//! The numbers in a TFM are fix_words: a 12.20 fixed point number in
//! design-size units, where the first byte is 0 for a positive value or 255
//! for a negative one.  This module scales them by the design size, so a
//! width is in scaled points at the design size, exactly as font_info holds
//! it in TeX.  Scaling to an "at" size is the font layer's job.
//!
//! Nothing here panics on a malformed file: every read is checked and every
//! failure is a TfmError.

use core::fmt;

/// 2^16 scaled points per point (unity, tex.web:2177).
pub const UNITY: i32 = 65_536;

/// Why a TFM file was rejected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TfmError {
    /// The file is shorter than its own length field says.
    TooShort,
    /// The length field does not match the sizes of the arrays.
    BadLength,
    /// The header is shorter than a checksum and a design size.
    BadHeader,
    /// The character range is empty or out of order.
    BadCharacterRange,
    /// One of the four metric arrays has no entries.
    EmptyArray,
    /// The design size is zero or negative.
    BadDesignSize,
    /// A fix_word has a first byte other than 0 or 255.
    BadFixWord,
    /// A character's metric index is out of range.
    BadMetricIndex,
    /// The first entry of a metric array is not zero.
    NonZeroOrigin,
    /// A ligature or kern entry points outside its program.
    BadLigKern,
    /// An extensible recipe names a character that does not exist.
    BadExtensible,
}

impl fmt::Display for TfmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self {
            Self::TooShort => "the file ends inside an array",
            Self::BadLength => "the length field does not match the arrays",
            Self::BadHeader => "the header is too short",
            Self::BadCharacterRange => "the character range is invalid",
            Self::EmptyArray => "a metric array is empty",
            Self::BadDesignSize => "the design size is not positive",
            Self::BadFixWord => "a fix_word is not in 12.20 form",
            Self::BadMetricIndex => "a character metric index is out of range",
            Self::NonZeroOrigin => "a metric array does not start with zero",
            Self::BadLigKern => "a ligature or kern entry is out of range",
            Self::BadExtensible => "an extensible recipe names a missing character",
        };
        f.write_str(what)
    }
}

impl std::error::Error for TfmError {}

/// The four kinds of a character's tag field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tag {
    /// The character has no ligature or extensible recipe.
    None,
    /// The remainder is the first ligature entry for this character.
    Ligature,
    /// The remainder is the next character in a chain of equal metrics.
    List,
    /// The remainder is the first extensible recipe for this character.
    Extensible,
}

/// One character's metrics, scaled by the design size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CharInfo {
    pub width: i32,
    pub height: i32,
    pub depth: i32,
    pub italic: i32,
    pub tag: Tag,
    /// The ligature, list or extensible index the tag selects.
    pub remainder: u8,
}

/// One four-byte entry of the ligature/kern program.
///
/// The bytes are kept raw because the program is a byte code: the first byte
/// is the skip count (or 128 plus it, for an entry that also has a next
/// character), the second is the next character, and the last two are the
/// ligature or kern, selected by the high bit of the third byte.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LigKern(pub [u8; 4]);

impl LigKern {
    /// How many following entries to skip.
    #[must_use]
    pub fn skip(self) -> u8 {
        self.0[0] & 0x7f
    }

    /// The character the entry applies after.
    #[must_use]
    pub fn next(self) -> u8 {
        self.0[1]
    }

    /// Whether the entry is a kern (the high bit of the third byte).
    #[must_use]
    pub fn is_kern(self) -> bool {
        self.0[2] >= 128
    }

    /// The ligature code, or the kern index, in the last two bytes.
    #[must_use]
    pub fn remainder(self) -> u16 {
        u16::from(self.0[2] & 0x7f) * 256 + u16::from(self.0[3])
    }
}

/// A parsed TFM file.
#[derive(Clone, Debug)]
pub struct Tfm {
    checksum: u32,
    design_size: i32,
    coding_scheme: Vec<u8>,
    family: Vec<u8>,
    first_char: u16,
    last_char: u16,
    char_info: Vec<CharInfo>,
    lig_kern: Vec<LigKern>,
    kern: Vec<i32>,
    extensible: Vec<[u8; 4]>,
    params: Vec<i32>,
}

/// A four-byte word, read big-endian.
fn word(bytes: &[u8], at: usize) -> Result<u32, TfmError> {
    let slice = bytes.get(at..at + 4).ok_or(TfmError::TooShort)?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// A 16-bit size field.
fn half(bytes: &[u8], at: usize) -> Result<u16, TfmError> {
    let slice = bytes.get(at..at + 2).ok_or(TfmError::TooShort)?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

/// A fix_word in 12.20 form, scaled by the design size.
///
/// The first byte must be 0 or 255 (tex.web:11124); the result is the value
/// in scaled points at the design size, truncated towards zero as Pascal's
/// division does.
fn fix_word(bytes: &[u8], at: usize, design_size: i32) -> Result<i32, TfmError> {
    let raw = word(bytes, at)?;
    let first = (raw >> 24) as u8;
    if first != 0 && first != 255 {
        return Err(TfmError::BadFixWord);
    }
    let value = raw as i32;
    Ok(((i64::from(value) * i64::from(design_size)) / (1 << 20)) as i32)
}

/// A length-prefixed string in the header, padded with zeros.
fn string_field(bytes: &[u8], at: usize, width: usize) -> Result<Vec<u8>, TfmError> {
    let field = bytes.get(at..at + width).ok_or(TfmError::TooShort)?;
    let len = usize::from(field[0]);
    if len > width - 1 {
        return Err(TfmError::BadHeader);
    }
    Ok(field[1..=len].to_vec())
}

impl Tfm {
    /// Parse a TFM file.
    pub fn parse(bytes: &[u8]) -> Result<Self, TfmError> {
        // The twelve size fields are 16-bit (tex.web:11006).
        let lf = usize::from(half(bytes, 0)?);
        let lh = usize::from(half(bytes, 2)?);
        let bc = half(bytes, 4)?;
        let ec = half(bytes, 6)?;
        let nw = usize::from(half(bytes, 8)?);
        let nh = usize::from(half(bytes, 10)?);
        let nd = usize::from(half(bytes, 12)?);
        let ni = usize::from(half(bytes, 14)?);
        let nl = usize::from(half(bytes, 16)?);
        let nk = usize::from(half(bytes, 18)?);
        let ne = usize::from(half(bytes, 20)?);
        let np = usize::from(half(bytes, 22)?);

        if bc > ec + 1 || ec > 255 {
            return Err(TfmError::BadCharacterRange);
        }
        if nw == 0 || nh == 0 || nd == 0 || ni == 0 {
            return Err(TfmError::EmptyArray);
        }
        // bc=ec+1 is the empty range, so this is computed without underflow.
        let chars = usize::from(ec) + 1 - usize::from(bc);
        if lf != 6 + lh + chars + nw + nh + nd + ni + nl + nk + ne + np {
            return Err(TfmError::BadLength);
        }
        if lh < 2 {
            return Err(TfmError::BadHeader);
        }
        // Every array entry is one four-byte word, and the size fields take
        // twelve halfwords, so the file is lf four-byte words long.
        if bytes.len() < lf * 4 {
            return Err(TfmError::TooShort);
        }

        let header = 24;
        let checksum = word(bytes, header)?;
        let design_size = (word(bytes, header + 4)? >> 4) as i32;
        if design_size < UNITY {
            return Err(TfmError::BadDesignSize);
        }

        // The header holds the coding scheme (40 bytes) and the family
        // (20 bytes), each a length byte and that many characters.  A short
        // header simply has no room for them, and TeX ignores both.
        let coding_scheme = if lh >= 12 {
            string_field(bytes, header + 8, 40)?
        } else {
            Vec::new()
        };
        let family = if lh >= 18 {
            string_field(bytes, header + 48, 20)?
        } else {
            Vec::new()
        };

        let char_at = header + lh * 4;
        let mut at = char_at;

        let mut char_info = Vec::with_capacity(chars);
        for _ in 0..chars {
            let raw = word(bytes, at)?;
            at += 4;
            let a = (raw >> 24) as u8;
            let b = (raw >> 16) as u8;
            let c = (raw >> 8) as u8;
            let d = raw as u8;
            // The second byte is two four-bit indices, height then depth
            // (tex.web:11076: b div 16 and b mod 16).
            if usize::from(a) >= nw
                || usize::from(b >> 4) >= nh
                || usize::from(b & 0x0f) >= nd
                || usize::from(c >> 2) >= ni
            {
                return Err(TfmError::BadMetricIndex);
            }
            // no_tag=0, lig_tag=1, list_tag=2, ext_tag=3 (tex.web:10576).
            let tag = match c & 3 {
                0 => Tag::None,
                1 => Tag::Ligature,
                2 => Tag::List,
                _ => Tag::Extensible,
            };
            if tag == Tag::Ligature && usize::from(d) >= nl {
                return Err(TfmError::BadLigKern);
            }
            if tag == Tag::Extensible && usize::from(d) >= ne {
                return Err(TfmError::BadExtensible);
            }
            char_info.push(CharInfo {
                width: 0,
                height: 0,
                depth: 0,
                italic: 0,
                tag,
                remainder: d,
            });
        }

        let width_at = at;
        at += nw * 4;
        let height_at = at;
        at += nh * 4;
        let depth_at = at;
        at += nd * 4;
        let italic_at = at;
        at += ni * 4;
        let lig_kern_at = at;
        at += nl * 4;
        let kern_at = at;
        at += nk * 4;
        let extensible_at = at;
        at += ne * 4;
        let param_at = at;

        // Fill the metrics now that the arrays have an address.
        for (i, info) in char_info.iter_mut().enumerate() {
            let raw = word(bytes, char_at + i * 4)?;
            let a = usize::from((raw >> 24) as u8);
            let b = (raw >> 16) as u8;
            let c = (raw >> 8) as u8;
            info.width = fix_word(bytes, width_at + a * 4, design_size)?;
            info.height = fix_word(bytes, height_at + usize::from(b >> 4) * 4, design_size)?;
            info.depth = fix_word(bytes, depth_at + usize::from(b & 0x0f) * 4, design_size)?;
            info.italic = fix_word(bytes, italic_at + usize::from(c >> 2) * 4, design_size)?;
        }

        // width[0], height[0], depth[0] and italic[0] are zero, so a
        // character with no metrics can point at them (tex.web:11142).
        for at in [width_at, height_at, depth_at, italic_at] {
            if fix_word(bytes, at, design_size)? != 0 {
                return Err(TfmError::NonZeroOrigin);
            }
        }

        let mut lig_kern = Vec::with_capacity(nl);
        for i in 0..nl {
            let raw = word(bytes, lig_kern_at + i * 4)?;
            lig_kern.push(LigKern(raw.to_be_bytes()));
        }
        let mut kern = Vec::with_capacity(nk);
        for i in 0..nk {
            kern.push(fix_word(bytes, kern_at + i * 4, design_size)?);
        }
        let mut extensible = Vec::with_capacity(ne);
        for i in 0..ne {
            extensible.push(word(bytes, extensible_at + i * 4)?.to_be_bytes());
        }

        // Parameters are scaled like the metrics, except the first: the slant
        // is a pure number (tex.web:11193).
        let mut params = Vec::with_capacity(np.max(7));
        for i in 0..np {
            if i == 0 {
                let raw = word(bytes, param_at)?;
                params.push((raw as i32) >> 4);
            } else {
                params.push(fix_word(bytes, param_at + i * 4, design_size)?);
            }
        }
        // TeX always has seven parameters (tex.web:11021).
        while params.len() < 7 {
            params.push(0);
        }

        Ok(Self {
            checksum,
            design_size,
            coding_scheme,
            family,
            first_char: bc,
            last_char: ec,
            char_info,
            lig_kern,
            kern,
            extensible,
            params,
        })
    }

    /// The checksum the font declared, for comparing a TFM with a PL file.
    #[must_use]
    pub fn checksum(&self) -> u32 {
        self.checksum
    }

    /// The design size in scaled points.
    #[must_use]
    pub fn design_size(&self) -> i32 {
        self.design_size
    }

    /// The coding scheme, as stored in the header.
    #[must_use]
    pub fn coding_scheme(&self) -> &[u8] {
        &self.coding_scheme
    }

    /// The family name, as stored in the header.
    #[must_use]
    pub fn family(&self) -> &[u8] {
        &self.family
    }

    /// The first character code that has a metric entry.
    #[must_use]
    pub fn first_char(&self) -> u16 {
        self.first_char
    }

    /// The last character code that has a metric entry.
    #[must_use]
    pub fn last_char(&self) -> u16 {
        self.last_char
    }

    /// The metrics of one character, if the file has an entry for it.
    #[must_use]
    pub fn char_info(&self, code: u16) -> Option<CharInfo> {
        if code < self.first_char || code > self.last_char {
            return None;
        }
        self.char_info
            .get(usize::from(code - self.first_char))
            .copied()
    }

    /// The ligature and kern program.
    #[must_use]
    pub fn lig_kern(&self) -> &[LigKern] {
        &self.lig_kern
    }

    /// The kern values the program indexes.
    #[must_use]
    pub fn kerns(&self) -> &[i32] {
        &self.kern
    }

    /// The extensible recipes, four bytes each.
    #[must_use]
    pub fn extensible(&self) -> &[[u8; 4]] {
        &self.extensible
    }

    /// One font parameter, scaled by the design size; the first is the slant.
    #[must_use]
    pub fn param(&self, i: usize) -> Option<i32> {
        self.params.get(i).copied()
    }

    /// All font parameters, padded to seven.
    #[must_use]
    pub fn params(&self) -> &[i32] {
        &self.params
    }
}
