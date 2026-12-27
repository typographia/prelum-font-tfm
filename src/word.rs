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
    /// A ligature instruction: the new character and the raw op byte.
    Ligature(u32, u8),
}

/// A character waiting on the right of the cursor.
///
/// A pseudo-ligature is TeX's `new_lig_item`: it stands for a character whose
/// component list is carried beside it, and `next` is the rest of the stack
/// when an instruction keeps the following character as well (tex.web:20285).
enum Right {
    Char(u32),
    LigItem {
        ch: u32,
        comps: Vec<u8>,
        next: Option<Box<Right>>,
    },
}

impl Right {
    fn ch(&self) -> u32 {
        match self {
            Self::Char(ch) | Self::LigItem { ch, .. } => *ch,
        }
    }
}

/// How many steps one word may take.  A program that rewrites a character to
/// itself would loop forever; TeX checks for an interrupt instead.
const BUDGET: u32 = 10_000;

/// The state of one word while `main_lig_loop` runs (tex.web:20230).
struct Word<'a> {
    tfm: &'a Tfm,
    chars: &'a [u32],
    at: usize,
    bchar: Option<u32>,
    out: Vec<Piece>,
    cur_l: Option<u32>,
    l_comp: Vec<u8>,
    lig_stack: Option<Right>,
    ligature_present: bool,
    lft_hit: bool,
    rt_hit: bool,
}

impl Word<'_> {
    fn cur_r(&self) -> Option<u32> {
        match &self.lig_stack {
            Some(node) => Some(node.ch()),
            None => self.bchar,
        }
    }

    fn lookahead(&mut self) {
        match self.chars.get(self.at) {
            Some(&ch) => {
                self.at += 1;
                self.lig_stack = Some(Right::Char(ch));
            }
            None => self.lig_stack = None,
        }
    }

    /// Record that the left or right boundary took part in a ligature
    /// (tex.web:20291).
    fn hit(&mut self) {
        if self.cur_l.is_none() {
            self.lft_hit = true;
        } else if self.lig_stack.is_none() {
            self.rt_hit = true;
        }
    }

    /// Finish the current left character (tex.web:20180).
    ///
    /// `right_boundary` is true for `wrapup(rt_hit)` and false for
    /// `wrapup(false)`: only the former lets a right boundary set the last
    /// subtype bit.
    fn wrapup(&mut self, right_boundary: bool) {
        let Some(ch) = self.cur_l else {
            return;
        };
        if !self.ligature_present {
            emit(&mut self.out, self.tfm, Some(ch), &self.l_comp, 0, false);
            return;
        }
        let mut boundaries = 0;
        if self.lft_hit {
            boundaries |= 2;
            self.lft_hit = false;
        }
        if right_boundary && self.rt_hit && self.lig_stack.is_none() {
            boundaries |= 1;
            self.rt_hit = false;
        }
        emit(
            &mut self.out,
            self.tfm,
            Some(ch),
            &self.l_comp,
            boundaries,
            true,
        );
        self.ligature_present = false;
    }

    /// Advance the cursor past the right character (tex.web:20205).
    ///
    /// Returns false at the right boundary: the word is finished.
    fn promote(&mut self) -> bool {
        let Some(node) = self.lig_stack.take() else {
            return false;
        };
        match node {
            Right::Char(ch) => {
                self.cur_l = Some(ch);
                self.l_comp = vec![ch as u8];
                self.ligature_present = false;
                self.lookahead();
                true
            }
            Right::LigItem { ch, comps, next } => {
                let had_comps = !comps.is_empty();
                self.cur_l = Some(ch);
                self.l_comp = comps;
                self.ligature_present = true;
                self.lig_stack = next.map(|node| *node);
                if self.lig_stack.is_none() && had_comps {
                    self.lookahead();
                }
                true
            }
        }
    }
}

/// Set a word: the characters in, the nodes they become out.
///
/// `start_at_boundary` runs the font's left boundary program first, which is
/// what TeX does when a word begins (tex.web:20138).  The right boundary is
/// the font's boundary character, if it has one.
#[must_use]
pub fn set_word(tfm: &Tfm, chars: &[u32], start_at_boundary: bool) -> Vec<Piece> {
    let Some(&first) = chars.first() else {
        return Vec::new();
    };
    let bchar = tfm.boundary_char();
    let label = tfm.boundary_label();

    // The first character is the left cursor unless the left boundary took
    // its place, in which case it is still waiting to be read.
    let mut word = if start_at_boundary && label.is_some() {
        Word {
            tfm,
            chars,
            at: 1,
            bchar,
            out: Vec::new(),
            cur_l: None,
            l_comp: Vec::new(),
            lig_stack: Some(Right::Char(first)),
            ligature_present: false,
            lft_hit: false,
            rt_hit: false,
        }
    } else {
        let mut word = Word {
            tfm,
            chars,
            at: 1,
            bchar,
            out: Vec::new(),
            cur_l: Some(first),
            l_comp: vec![first as u8],
            lig_stack: None,
            ligature_present: false,
            lft_hit: false,
            rt_hit: false,
        };
        word.lookahead();
        word
    };

    let mut steps = 0u32;
    loop {
        steps += 1;
        if steps > BUDGET {
            break;
        }
        let start = match word.cur_l {
            None => label,
            Some(ch) => tfm.lig_kern_start(u16::try_from(ch).unwrap_or(u16::MAX)),
        };
        let step = match (start, word.cur_r()) {
            // The boundary label is already a program address; a character's
            // remainder is an instruction that may itself be a restart marker.
            (Some(k), Some(r)) => search(tfm, k, r, word.cur_l.is_some()),
            _ => Step::Stop,
        };
        match step {
            Step::Stop => {
                word.wrapup(true);
                if !word.promote() {
                    break;
                }
            }
            Step::Kern(width) => {
                // tex.web:20296: a kern finishes the character with the
                // current `rt_hit`; it does not itself count as a boundary
                // hit (the `hit` is only in the ligature branch).
                word.wrapup(true);
                word.out.push(Piece::Kern(width));
                if !word.promote() {
                    break;
                }
            }
            Step::Ligature(rem, op) => {
                word.hit();
                match op {
                    // Current becomes `rem`; the right character survives.
                    1 | 5 => {
                        word.cur_l = Some(rem);
                        word.ligature_present = true;
                    }
                    // Right becomes `rem`; the old right stays in its
                    // component list.
                    2 | 6 => {
                        let old = word.lig_stack.take();
                        let next = match old {
                            None => {
                                word.bchar = None;
                                Right::LigItem {
                                    ch: rem,
                                    comps: Vec::new(),
                                    next: None,
                                }
                            }
                            Some(Right::Char(ch)) => Right::LigItem {
                                ch: rem,
                                comps: vec![ch as u8],
                                next: None,
                            },
                            Some(Right::LigItem { comps, next, .. }) => Right::LigItem {
                                ch: rem,
                                comps,
                                next,
                            },
                        };
                        word.lig_stack = Some(next);
                    }
                    // Insert `rem` before the surviving right character.
                    3 => {
                        let old = word.lig_stack.take();
                        word.lig_stack = Some(Right::LigItem {
                            ch: rem,
                            comps: Vec::new(),
                            next: old.map(Box::new),
                        });
                    }
                    // Pack the current character, then start a new pending
                    // character from `rem` (tex.web:20296).
                    7 | 11 => {
                        word.wrapup(false);
                        word.cur_l = Some(rem);
                        word.l_comp.clear();
                        word.ligature_present = true;
                    }
                    // Othercases (`=:`): current and right both become
                    // components of `rem`.
                    _ => {
                        word.cur_l = Some(rem);
                        word.ligature_present = true;
                        if word.lig_stack.is_none() {
                            word.wrapup(true);
                            break;
                        }
                        match word.lig_stack.take() {
                            Some(Right::Char(ch)) => {
                                word.l_comp.push(ch as u8);
                                word.lookahead();
                            }
                            Some(Right::LigItem { comps, next, .. }) => {
                                let had_comps = !comps.is_empty();
                                word.l_comp.extend(comps);
                                word.lig_stack = next.map(|node| *node);
                                if word.lig_stack.is_none() && had_comps {
                                    word.lookahead();
                                }
                            }
                            None => unreachable!(),
                        }
                        continue;
                    }
                }
                if op > 4 && op != 7 {
                    word.wrapup(true);
                    if !word.promote() {
                        break;
                    }
                }
            }
        }
    }
    word.out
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
    let op = inst.0[2];
    if op >= 128 {
        return tfm
            .kern(usize::from(inst.remainder()))
            .map_or(Step::Stop, Step::Kern);
    }
    Step::Ligature(u32::from(inst.0[3]), op)
}
/// The standard TFM kern between two characters, ignoring ligatures.
///
/// LuaTeX's ghost glyphs use this during inter-glyph kerning
/// (`raw_get_kern`, font/texfont.c).
pub fn kern_pair(tfm: &Tfm, left: u16, right: u16) -> Option<i32> {
    let k = tfm.lig_kern_start(left)?;
    match search(tfm, k, u32::from(right), true) {
        Step::Kern(width) => Some(width),
        _ => None,
    }
}
