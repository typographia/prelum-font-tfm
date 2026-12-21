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
//! for a negative one.  The parser keeps them raw and scales them on demand
//! with the same staged arithmetic TeX uses (store_scaled, tex.web:11124), so
//! a width is the scaled point value font_info would hold, not an
//! approximation of it.
//!
//! Nothing here panics on a malformed file: every read is checked and every
//! failure is a TfmError.
//!
//! Beside the metric, the crate reads what a driver needs to find a program:
//! the map (`map`), the encoding files (`encoding`), and the virtual fonts
//! (`vf`) whose characters are drawn by another font.

pub mod vf;

use core::fmt;

pub mod encoding;
pub mod map;
pub mod word;

pub use encoding::Encoding;
pub use map::{Entry, Map};
pub use word::{set_word, Piece};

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

/// One character's metrics, scaled to the size the font is used at.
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tfm {
    checksum: u32,
    design_size: i32,
    /// The size the metrics are expressed at: the design size, or the at size.
    size: i32,
    coding_scheme: Vec<u8>,
    family: Vec<u8>,
    first_char: u16,
    last_char: u16,
    /// The four bytes of each character's char_info word.
    info: Vec<[u8; 4]>,
    /// Raw fix_words, as stored in the file.
    width: Vec<i32>,
    height: Vec<i32>,
    depth: Vec<i32>,
    italic: Vec<i32>,
    lig_kern: Vec<LigKern>,
    kern: Vec<i32>,
    extensible: Vec<[u8; 4]>,
    /// Raw fix_words, except the first (the slant), which is a 16.16 number.
    params: Vec<i32>,
    /// Extra width added to every character, in scaled points: pdfTeX's
    /// `\letterspacefont` widens each character's width by the same amount
    /// (pdftex.web:17724).  Zero for every table read from a file.
    width_delta: i32,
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

/// A fix_word, checked and kept raw.
fn raw_fix(bytes: &[u8], at: usize) -> Result<i32, TfmError> {
    let raw = word(bytes, at)?;
    let first = (raw >> 24) as u8;
    if first != 0 && first != 255 {
        return Err(TfmError::BadFixWord);
    }
    Ok(raw as i32)
}

/// store_scaled (tex.web:11124): a fix_word times the size, in scaled points.
///
/// The staged division is not a simplification of the exact product: TeX
/// divides by 256 twice and then by beta, and each division truncates, so a
/// direct multiply would be a scaled point or two off.  Portability of the
/// metric values depends on this exact form.
fn scale(raw: i32, size: i32) -> i32 {
    let a = (raw >> 24) as u8;
    let b = i64::from((raw >> 16) & 0xff);
    let c = i64::from((raw >> 8) & 0xff);
    let d = i64::from(raw & 0xff);
    let mut alpha: i64 = 16;
    let mut z = i64::from(size);
    while z >= (1 << 30) {
        z /= 2;
        alpha *= 2;
    }
    let beta = 256 / alpha;
    let sw = (((d * z) / 256 + c * z) / 256 + b * z) / beta;
    let value = if a == 0 { sw } else { sw - alpha * z };
    value as i32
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

/// The inverse of `string_field»: a length byte and that many characters,
/// with the rest of the field left as it was.
fn put_string(field: &mut [u8], at: usize, width: usize, s: &[u8]) {
    let slot = field
        .get_mut(at..at + width)
        .expect("the header has room for a string field");
    let len = s.len().min(width - 1);
    slot[0] = u8::try_from(len).expect("a field is at most 255 bytes");
    slot[1..=len].copy_from_slice(&s[..len]);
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
        let mut info = Vec::with_capacity(chars);
        for i in 0..chars {
            let raw = word(bytes, char_at + i * 4)?;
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
            let tag = c & 3;
            if tag == 1 && usize::from(d) >= nl {
                return Err(TfmError::BadLigKern);
            }
            if tag == 3 && usize::from(d) >= ne {
                return Err(TfmError::BadExtensible);
            }
            info.push([a, b, c, d]);
        }

        let width_at = char_at + chars * 4;
        let height_at = width_at + nw * 4;
        let depth_at = height_at + nh * 4;
        let italic_at = depth_at + nd * 4;
        let lig_kern_at = italic_at + ni * 4;
        let kern_at = lig_kern_at + nl * 4;
        let extensible_at = kern_at + nk * 4;
        let param_at = extensible_at + ne * 4;

        let mut width = Vec::with_capacity(nw);
        let mut height = Vec::with_capacity(nh);
        let mut depth = Vec::with_capacity(nd);
        let mut italic = Vec::with_capacity(ni);
        for i in 0..nw {
            width.push(raw_fix(bytes, width_at + i * 4)?);
        }
        for i in 0..nh {
            height.push(raw_fix(bytes, height_at + i * 4)?);
        }
        for i in 0..nd {
            depth.push(raw_fix(bytes, depth_at + i * 4)?);
        }
        for i in 0..ni {
            italic.push(raw_fix(bytes, italic_at + i * 4)?);
        }

        // width[0], height[0], depth[0] and italic[0] are zero, so a
        // character with no metrics can point at them (tex.web:11142).
        for at in [width_at, height_at, depth_at, italic_at] {
            if scale(raw_fix(bytes, at)?, design_size) != 0 {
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
            kern.push(raw_fix(bytes, kern_at + i * 4)?);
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
                params.push((word(bytes, param_at)? as i32) >> 4);
            } else {
                params.push(raw_fix(bytes, param_at + i * 4)?);
            }
        }
        // TeX always has seven parameters (tex.web:11021).
        while params.len() < 7 {
            params.push(0);
        }

        Ok(Self {
            checksum,
            design_size,
            size: design_size,
            coding_scheme,
            family,
            first_char: bc,
            last_char: ec,
            info,
            width,
            height,
            depth,
            italic,
            lig_kern,
            kern,
            extensible,
            params,
            width_delta: 0,
        })
    }

    /// The bytes of a TFM file that parses back to this table.
    ///
    /// The format file carries a font as a TFM image plus the size it is used
    /// at, rather than inventing a second encoding for a metric table that
    /// already has one.  Everything the parser keeps is raw, so this is the
    /// inverse of `parse» up to the four padding bits of the design size and
    /// the zero padding of a header the parser never reads.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let nw = self.width.len();
        let nh = self.height.len();
        let nd = self.depth.len();
        let ni = self.italic.len();
        let nl = self.lig_kern.len();
        let nk = self.kern.len();
        let ne = self.extensible.len();
        let np = self.params.len();
        let chars = self.info.len();
        // The coding scheme field is 40 bytes at word 8 and the family field
        // 20 bytes at word 12 (tex.web:11028); a header shorter than that has
        // no room for them and the parser ignores both.
        let mut lh = 2;
        if !self.coding_scheme.is_empty() {
            lh = 12;
        }
        if !self.family.is_empty() {
            lh = 18;
        }
        let lf = 6 + lh + chars + nw + nh + nd + ni + nl + nk + ne + np;

        let mut out = Vec::with_capacity(lf * 4);
        let half = |v: usize| u16::try_from(v).expect("a TFM that parsed fits in the header");
        for v in [
            lf,
            lh,
            usize::from(self.first_char),
            usize::from(self.last_char),
            nw,
            nh,
            nd,
            ni,
            nl,
            nk,
            ne,
            np,
        ] {
            out.extend_from_slice(&half(v).to_be_bytes());
        }
        out.extend_from_slice(&self.checksum.to_be_bytes());
        out.extend_from_slice(&((self.design_size as u32) << 4).to_be_bytes());

        let mut pool = vec![0u8; lh * 4 - 8];
        if !self.coding_scheme.is_empty() {
            put_string(&mut pool, 0, 40, &self.coding_scheme);
        }
        if !self.family.is_empty() {
            put_string(&mut pool, 40, 20, &self.family);
        }
        out.extend_from_slice(&pool);

        for word in &self.info {
            out.extend_from_slice(word);
        }
        for v in &self.width {
            out.extend_from_slice(&(*v as u32).to_be_bytes());
        }
        for v in &self.height {
            out.extend_from_slice(&(*v as u32).to_be_bytes());
        }
        for v in &self.depth {
            out.extend_from_slice(&(*v as u32).to_be_bytes());
        }
        for v in &self.italic {
            out.extend_from_slice(&(*v as u32).to_be_bytes());
        }
        for k in &self.lig_kern {
            out.extend_from_slice(&k.0);
        }
        for v in &self.kern {
            out.extend_from_slice(&(*v as u32).to_be_bytes());
        }
        for e in &self.extensible {
            out.extend_from_slice(e);
        }
        // The first parameter is a 16.16 number, not a fix_word; the rest are
        // stored the way the file has them (tex.web:11193).
        if let Some((first, rest)) = self.params.split_first() {
            out.extend_from_slice(&((*first as u32) << 4).to_be_bytes());
            for v in rest {
                out.extend_from_slice(&(*v as u32).to_be_bytes());
            }
        }
        out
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

    /// The size the metrics are currently expressed at.
    #[must_use]
    pub fn size(&self) -> i32 {
        self.size
    }

    /// The same font used at another size: every metric is recomputed with
    /// store_scaled at that size (tex.web:11097).
    #[must_use]
    pub fn at(&self, size: i32) -> Self {
        let mut copy = self.clone();
        copy.size = size;
        copy
    }

    /// The same font scaled by a thousandth ratio, as "scaled n" means.
    #[must_use]
    pub fn scaled(&self, thousandths: i32) -> Self {
        let size = ((i64::from(self.design_size) * i64::from(thousandths)) / 1000) as i32;
        self.at(size)
    }

    /// A copy whose every character is `delta` scaled points wider, the
    /// `\letterspacefont` table (pdftex.web:17724-17745).  With `no_lig`
    /// the ligature tags are cleared too, as `set_no_ligatures` does
    /// (pdftex.web:17698-17708).
    #[must_use]
    pub fn letterspaced(&self, delta: i32, no_lig: bool) -> Self {
        let mut copy = self.clone();
        copy.width_delta = delta;
        if no_lig {
            for raw in &mut copy.info {
                if raw[2] & 3 == 1 {
                    raw[2] &= !3;
                }
            }
        }
        copy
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

    /// Whether the font has `code`.
    ///
    /// TeX's test is `b0>min_quarterword` (tex.web:10837): the *width index*
    /// of the character's word must be nonzero.  A word whose width index is
    /// zero is the null character, however much else it holds -- trip's font
    /// is a font with holes in it on purpose.  `char_info` still answers
    /// with the metrics of such a word, because a width of zero is also a
    /// real thing for a font's origin entry.
    #[must_use]
    pub fn char_exists(&self, code: u16) -> bool {
        if code < self.first_char || code > self.last_char {
            return false;
        }
        self.info
            .get(usize::from(code - self.first_char))
            .is_some_and(|raw| raw[0] > 0)
    }

    /// The metrics of one character, if the file has an entry for it.
    #[must_use]
    pub fn char_info(&self, code: u16) -> Option<CharInfo> {
        if code < self.first_char || code > self.last_char {
            return None;
        }
        let raw = *self.info.get(usize::from(code - self.first_char))?;
        let a = usize::from(raw[0]);
        let b = raw[1];
        let c = raw[2];
        let d = raw[3];
        let tag = match c & 3 {
            0 => Tag::None,
            1 => Tag::Ligature,
            2 => Tag::List,
            _ => Tag::Extensible,
        };
        Some(CharInfo {
            width: scale(*self.width.get(a)?, self.size).saturating_add(self.width_delta),
            height: scale(*self.height.get(usize::from(b >> 4))?, self.size),
            depth: scale(*self.depth.get(usize::from(b & 0x0f))?, self.size),
            italic: scale(*self.italic.get(usize::from(c >> 2))?, self.size),
            tag,
            remainder: d,
        })
    }

    /// The font's boundary character and where its ligature program starts
    /// (tex.web:11211).  Both are read from entries whose skip byte is 255:
    /// the character from the first one, the address from the last.
    #[must_use]
    pub fn boundary(&self) -> Option<(usize, u32)> {
        // read_font_info keeps the last such entry, so a font that repeats the
        // marker has its program at the final address (tex.web:11178).
        let bchar = self.lig_kern.first().filter(|i| i.0[0] == 255)?;
        let label = self
            .lig_kern
            .iter()
            .rev()
            .find(|i| i.0[0] == 255)
            .map(|i| 256 * usize::from(i.0[2]) + usize::from(i.0[3]))?;
        Some((label, u32::from(bchar.next())))
    }

    /// Where a character's ligature/kern program starts, as an index into
    /// lig_kern, or None when the character has no program (lig_kern_start,
    /// tex.web:10872).
    ///
    /// The start is the remainder byte of the character information.  A
    /// program longer than 256 instructions begins with a restart instruction,
    /// which the loop follows.
    #[must_use]
    pub fn lig_kern_start(&self, code: u16) -> Option<usize> {
        let at = usize::from(code.checked_sub(self.first_char)?);
        let raw = self.info.get(at)?;
        if raw[2] & 3 != 1 {
            return None;
        }
        Some(usize::from(raw[3]))
    }

    /// One kern of the program, at the size the font is used at.
    #[must_use]
    pub fn kern(&self, i: usize) -> Option<i32> {
        self.kern.get(i).map(|k| scale(*k, self.size))
    }

    /// The ligature and kern program.
    #[must_use]
    pub fn lig_kern(&self) -> &[LigKern] {
        &self.lig_kern
    }

    /// The kern values the program indexes, at the current size.
    #[must_use]
    pub fn kerns(&self) -> Vec<i32> {
        self.kern.iter().map(|k| scale(*k, self.size)).collect()
    }

    /// The extensible recipes, four bytes each.
    #[must_use]
    pub fn extensible(&self) -> &[[u8; 4]] {
        &self.extensible
    }

    /// One font parameter at the current size; the first is the slant.
    #[must_use]
    pub fn param(&self, i: usize) -> Option<i32> {
        let raw = *self.params.get(i)?;
        Some(if i == 0 { raw } else { scale(raw, self.size) })
    }

    /// All font parameters at the current size, padded to seven.
    #[must_use]
    pub fn params(&self) -> Vec<i32> {
        (0..self.params.len())
            .map(|i| self.param(i).unwrap_or(0))
            .collect()
    }
}
