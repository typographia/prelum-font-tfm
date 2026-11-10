//! Virtual fonts (`VF`): a metric whose glyphs live in another font.
//!
//! A `ptmb8t.tfm` is a *virtual* font -- T1-encoded Times bold -- and it has
//! no `ptmb8t.pfb` at all.  Its `.vf` says which real font each character
//! comes from, and the driver is expected to follow: `pdftex` writes the
//! base font into the PDF, `dvips` and `dvisvgm` substitute it.  This is the
//! part of that which a renderer needs: for each character code, the base
//! font and the code there.
//!
//! The format is the DVI's, so the opcodes are `dvicodes.h`'s: `pre`, a
//! `fnt_def` per base font, then one packet per character
//! (`vfware`: `vf_parse`).

/// What one character's packet says it draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    /// The index into [`VirtualFont::fonts`] of the font the glyph is in.
    pub font: u16,
    /// The code in that font.
    pub code: u32,
}

/// A virtual font's character-to-base-glyph map.
#[derive(Clone, Debug, Default)]
pub struct VirtualFont {
    /// The base fonts, by the name the `.vf` gives them.
    pub fonts: Vec<Vec<u8>>,
    /// Per character code, the glyph it draws, when the packet is one
    /// `set_char` and nothing else -- which is what an encoding-change
    /// virtual font is.
    pub chars: Vec<Option<Glyph>>,
}

impl VirtualFont {
    /// Read a `.vf`, or `None` when it is not one.
    ///
    /// A record is `[packet length][character code][width 3][packet]`, and a
    /// packet is DVI opcodes (`process_vf_file` in dvipdfm-x's `vf.c`), which
    /// is why this reads the length first and the character inside.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<VirtualFont> {
        if *bytes.first()? != 247 {
            // `pre` (dvicodes.h:95).
            return None;
        }
        // The identifier follows `pre`; 202 is the version this reads.
        if *bytes.get(1)? != 202 {
            return None;
        }
        let mut at = 2usize;
        let comment = usize::from(*bytes.get(at)?);
        at += 1 + comment;
        at += 4; // checksum
        at += 4; // design size

        let quad = |at: &mut usize| -> Option<u32> {
            let slice = bytes.get(*at..*at + 4)?;
            *at += 4;
            Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
        };

        let mut vf = VirtualFont {
            chars: vec![None; 256],
            ..VirtualFont::default()
        };
        loop {
            let code = usize::from(*bytes.get(at)?);
            at += 1;
            match code {
                248 => break, // `post`
                243..=246 => {
                    let mut index = 0usize;
                    for _ in 0..(code - 242) {
                        index = index * 256 + usize::from(*bytes.get(at)?);
                        at += 1;
                    }
                    at += 4; // checksum
                    at += 4; // size
                    at += 4; // design size
                    let area_len = usize::from(*bytes.get(at)?);
                    at += 1 + area_len;
                    let name_len = usize::from(*bytes.get(at)?);
                    at += 1;
                    let name = bytes.get(at..at + name_len)?.to_vec();
                    at += name_len;
                    if vf.fonts.len() <= index {
                        vf.fonts.resize(index + 1, Vec::new());
                    }
                    vf.fonts[index] = name;
                }
                0..=241 => {
                    let length = code;
                    let ch = u32::from(*bytes.get(at)?);
                    at += 1 + 3; // the character, then its TFM width
                    let packet = bytes.get(at..at + length)?;
                    at += length;
                    vf.record(ch, packet);
                }
                242 => {
                    let length = quad(&mut at)? as usize;
                    let ch = quad(&mut at)?;
                    at += 4; // TFM width
                    let packet = bytes.get(at..at + length)?;
                    at += length;
                    vf.record(ch, packet);
                }
                _ => break,
            }
        }
        Some(vf)
    }

    /// The base font a character code draws from, and the code there.
    #[must_use]
    pub fn glyph(&self, code: u32) -> Option<(&[u8], u32)> {
        let glyph = self.chars.get(code as usize)?.as_ref()?;
        let name = self.fonts.get(usize::from(glyph.font))?;
        Some((name, glyph.code))
    }

    /// Note what the packet of character `code` draws, when it draws
    /// something this reads.
    fn record(&mut self, code: u32, packet: &[u8]) {
        let Some(glyph) = read_packet(packet) else {
            return;
        };
        let slot = code as usize;
        if self.chars.len() <= slot {
            self.chars.resize(slot + 1, None);
        }
        self.chars[slot] = Some(glyph);
    }
}

/// What a packet draws: the last `set_char` it holds, in whichever font was
/// current.  A packet that rules or stacks boxes is not one this reads, and
/// its last `set_char` is the closest answer a renderer can give.
fn read_packet(packet: &[u8]) -> Option<Glyph> {
    let mut at = 0usize;
    let mut font = 0u16;
    let mut drawn = None;
    while let Some(&op) = packet.get(at) {
        at += 1;
        match op {
            0..=127 => drawn = Some(Glyph { font, code: u32::from(op) }),
            128..=131 => {
                let mut value = 0u32;
                for _ in 0..(op - 127) {
                    value = value.saturating_mul(256) + u32::from(*packet.get(at)?);
                    at += 1;
                }
                drawn = Some(Glyph { font, code: value });
            }
            132 | 137 => at += 8,     // set_rule, put_rule: height and width
            133..=136 => at += usize::from(op - 132), // put1..4
            138 | 141 | 142 => {}     // nop, push, pop
            143..=146 => at += usize::from(op - 142), // right1..4
            147 => {}
            148..=151 => at += usize::from(op - 147), // w1..4
            152 => {}
            153..=156 => at += usize::from(op - 152), // x1..4
            157..=160 => at += usize::from(op - 156), // down1..4
            161 => {}
            162..=165 => at += usize::from(op - 161), // y1..4
            166 => {}
            167..=170 => at += usize::from(op - 166), // z1..4
            171..=234 => font = u16::from(op - 171),
            235..=238 => {
                let mut value = 0u32;
                for _ in 0..(op - 234) {
                    value = value.saturating_mul(256) + u32::from(*packet.get(at)?);
                    at += 1;
                }
                font = u16::try_from(value).unwrap_or(0);
            }
            239..=242 => {
                let mut len = 0usize;
                for _ in 0..(op - 238) {
                    len = len.saturating_mul(256) + usize::from(*packet.get(at)?);
                    at += 1;
                }
                at += len;
            }
            _ => break,
        }
    }
    drawn
}
