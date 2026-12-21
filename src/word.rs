//! Setting a word: the ligature and kern program (tex.web:20230).
//!
//! The program is a byte code in the TFM: each instruction names a character
//! that may follow the current one and an operation, so a word is not a
//! sequence of adjacent glyphs but one unit that is tested pair by pair.
//!
//! The engine takes the characters of a word and returns the nodes they
//! become: glyphs, ligatures with their component lists, and kerns.  It is
//! character-driven so that two callers can share it -- the interpreter,
//! which reads the characters from the token stream, and the hyphenation
//! pass, which re-sets a word after a break has been found inside a ligature
//! (tex.web:17622).

use crate::{CharInfo, LigKern, Tfm};

/// One node the program produced.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Piece {
    /// A character that stayed one.
    Glyph {
        /// The character code.
        ch: u32,
        /// Its metrics.
        info: CharInfo,
    },
    /// A character made from several (tex.web:3003).
    Ligature {
        /// The ligature's own character code.
        ch: u32,
        /// Its metrics.
        info: CharInfo,
        /// The characters it replaced, in order.
        components: Vec<u8>,
        /// Bit 1 for the left boundary, bit 0 for the right (tex.web:3013).
        boundaries: u8,
    },
    /// A kern between two characters.
    Kern(i32),
    /// A character the font does not have.
    Missing(u32),
}

/// What one instruction does to the characters at the cursor.
enum Step {
    /// No instruction matches: the left character is finished.
    Stop,
    /// A kern of this width between the two characters.
    Kern(i32),
    /// The left character becomes this one and the right one is consumed;
    /// the number is how many characters are then passed over.
    Left(u32, u8),
    /// The left character becomes this one and the right one is tested again.
    LeftKeep(u32),
    /// The right character becomes this one and the left one is tested again;
    /// the number is how many characters are then passed over.
    Right(u32, u8),
}

/// How many steps one word may take.  A program that rewrites a character to
/// itself would loop forever; TeX checks for an interrupt instead.
const BUDGET: u32 = 10_000;

/// Set a word: the characters in, the nodes they become out.
///
/// `start_at_boundary` runs the font's left boundary program first, which is
/// what TeX does when a word begins (tex.web:20138).  The right boundary is
/// the font's boundary character, if it has one.
#[must_use]
pub fn set_word(tfm: &Tfm, chars: &[u32], start_at_boundary: bool) -> Vec<Piece> {
    let mut out = Vec::new();
    let Some(&first) = chars.first() else {
        return out;
    };
    let boundary = tfm.boundary();
    let bchar = boundary.map(|(_, ch)| ch);
    let label = boundary.map(|(i, _)| i);

    // The first character is the left cursor unless the left boundary took
    // its place, in which case it is still waiting to be read.
    let mut at = if start_at_boundary { 0 } else { 1 };
    let mut cur_l: Option<u32> = if start_at_boundary { None } else { Some(first) };
    let mut l_comp: Vec<u8> = if start_at_boundary {
        Vec::new()
    } else {
        vec![first as u8]
    };
    let mut lft_hit = start_at_boundary;
    let (mut cur_r, mut at_end) = lookahead(chars, &mut at, bchar);
    let mut r_comp = components_of(cur_r, at_end);

    let mut steps = 0u32;
    loop {
        steps += 1;
        if steps > BUDGET {
            break;
        }
        let start = match cur_l {
            None => label,
            Some(ch) => tfm.lig_kern_start(u16::try_from(ch).unwrap_or(u16::MAX)),
        };
        let step = match (start, cur_r) {
            // The boundary label is already a program address; a character's
            // remainder is an instruction that may itself be a restart marker.
            (Some(k), Some(r)) => search(tfm, k, r, cur_l.is_some()),
            _ => Step::Stop,
        };
        match step {
            Step::Stop => {
                emit(&mut out, tfm, cur_l, &l_comp, boundaries(lft_hit, false), false);
                if at_end {
                    break;
                }
                cur_l = cur_r;
                l_comp = std::mem::take(&mut r_comp);
                lft_hit = false;
                (cur_r, at_end) = lookahead(chars, &mut at, bchar);
                r_comp = components_of(cur_r, at_end);
            }
            Step::Kern(width) => {
                emit(&mut out, tfm, cur_l, &l_comp, boundaries(lft_hit, false), false);
                out.push(Piece::Kern(width));
                if at_end {
                    break;
                }
                cur_l = cur_r;
                l_comp = std::mem::take(&mut r_comp);
                lft_hit = false;
                (cur_r, at_end) = lookahead(chars, &mut at, bchar);
                r_comp = components_of(cur_r, at_end);
            }
            Step::Left(ch, pass) => {
                if at_end {
                    // The right boundary was consumed too: the ligature is
                    // the last character of the word (tex.web:20301).
                    emit(&mut out, tfm, Some(ch), &l_comp, boundaries(lft_hit, true), true);
                    break;
                }
                // The right character becomes part of the ligature -- unless
                // the left side is the boundary, which is not a component
                // (\oundary+q -> q' keeps an empty list).
                if cur_l.is_some() {
                    l_comp.append(&mut r_comp);
                }
                cur_l = Some(ch);
                if pass > 0 {
                    // The ligature is packed now, and the characters that
                    // follow it are passed over (tex.web:20291).
                    emit(&mut out, tfm, cur_l, &l_comp, boundaries(lft_hit, false), true);
                    lft_hit = false;
                    let mut n = pass;
                    while n > 0 && !at_end {
                        emit(&mut out, tfm, cur_r, &r_comp, 0, false);
                        (cur_r, at_end) = lookahead(chars, &mut at, bchar);
                        r_comp = components_of(cur_r, at_end);
                        n -= 1;
                    }
                    if at_end {
                        break;
                    }
                    cur_l = cur_r;
                    l_comp = std::mem::take(&mut r_comp);
                }
                (cur_r, at_end) = lookahead(chars, &mut at, bchar);
                r_comp = components_of(cur_r, at_end);
            }
            Step::LeftKeep(ch) => cur_l = Some(ch),
            Step::Right(ch, pass) => {
                // The right character is replaced, so its components are the
                // replacement alone.
                cur_r = Some(ch);
                r_comp = vec![ch as u8];
                if pass > 0 {
                    emit(&mut out, tfm, cur_l, &l_comp, boundaries(lft_hit, false), true);
                    lft_hit = false;
                    let mut n = pass;
                    while n > 0 && !at_end {
                        emit(&mut out, tfm, cur_r, &r_comp, 0, false);
                        (cur_r, at_end) = lookahead(chars, &mut at, bchar);
                        r_comp = components_of(cur_r, at_end);
                        n -= 1;
                    }
                    if at_end {
                        break;
                    }
                    cur_l = cur_r;
                    l_comp = std::mem::take(&mut r_comp);
                }
            }
        }
    }
    out
}

/// The next character of the word, or the boundary when there is none.
fn lookahead(chars: &[u32], at: &mut usize, bchar: Option<u32>) -> (Option<u32>, bool) {
    match chars.get(*at) {
        Some(&c) => {
            *at += 1;
            (Some(c), false)
        }
        None => (bchar, true),
    }
}

/// The component list of a single right character.
fn components_of(ch: Option<u32>, at_end: bool) -> Vec<u8> {
    if at_end {
        Vec::new()
    } else {
        ch.map(|c| vec![c as u8]).unwrap_or_default()
    }
}

/// The subtype bits of a ligature node (tex.web:3013).
fn boundaries(left: bool, right: bool) -> u8 {
    u8::from(left) * 2 + u8::from(right)
}

/// Append one character, as a glyph or as a ligature with its components.
///
/// `ligature` is TeX's `ligature_present` (tex.web:20290): a ligature is a
/// ligature node even when it replaced a single character with the boundary
/// (u + boundary -> r keeps the one component `u`), so the count of
/// components does not decide it.
fn emit(
    out: &mut Vec<Piece>,
    tfm: &Tfm,
    ch: Option<u32>,
    components: &[u8],
    boundaries: u8,
    ligature: bool,
) {
    let Some(ch) = ch else {
        return;
    };
    // A character the font does not have is `char_warning`'s business, and
    // `char_exists` is what says so (tex.web:10837).
    let Some(info) = u16::try_from(ch)
        .ok()
        .filter(|&c| tfm.char_exists(c))
        .and_then(|c| tfm.char_info(c))
    else {
        out.push(Piece::Missing(ch));
        return;
    };
    if ligature {
        out.push(Piece::Ligature {
            ch,
            info,
            components: components.to_vec(),
            boundaries,
        });
    } else {
        out.push(Piece::Glyph { ch, info });
    }
}

/// The first instruction to test, following the indirection a boundary entry
/// introduces (tex.web:20257).
fn first(tfm: &Tfm, k: usize) -> Option<usize> {
    let inst = tfm.lig_kern().get(k)?;
    if inst.0[0] > 128 {
        // A restart instruction: the high byte of the offset is the op byte
        // (lig_kern_restart, tex.web:10873).
        Some(256 * usize::from(inst.0[2]) + usize::from(inst.0[3]))
    } else {
        Some(k)
    }
}

/// Walk the program from k until an instruction matches cur_r
/// (tex.web:20266).
fn search(tfm: &Tfm, k: usize, cur_r: u32, restart: bool) -> Step {
    let program = tfm.lig_kern();
    let mut k = match if restart { first(tfm, k) } else { Some(k) } {
        Some(k) => k,
        None => return Step::Stop,
    };
    loop {
        let Some(inst) = program.get(k).copied() else {
            return Step::Stop;
        };
        if u32::from(inst.next()) == cur_r && inst.0[0] <= 128 {
            return action(tfm, &inst);
        }
        let raw = inst.0[0];
        if raw == 0 {
            k += 1;
        } else if raw >= 128 {
            return Step::Stop;
        } else {
            k += usize::from(raw) + 1;
        }
    }
}

/// What the matching instruction asks for (tex.web:20285).
fn action(tfm: &Tfm, inst: &LigKern) -> Step {
    let c = inst.0[2];
    if c >= 128 {
        return tfm
            .kern(usize::from(inst.remainder()))
            .map_or(Step::Stop, Step::Kern);
    }
    let ch = u32::from(inst.0[3]);
    // The op byte is 4a+2b+c: c says whether the right character survives, b
    // whether the left one does, and a how many characters are passed over.
    // The component list makes b and c exact; a is the pass-over count.
    match c & 0x7f {
        2 | 3 => Step::Right(ch, 0),
        6 => Step::Right(ch, 1),
        7 => Step::LeftKeep(ch),
        5 => Step::Left(ch, 1),
        11 => Step::Left(ch, 2),
        _ => Step::Left(ch, 0),
    }
}
