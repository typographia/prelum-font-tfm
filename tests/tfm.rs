//! TFM parsing, checked against cmr10 and a hand-built file.
//!
//! Test names follow the obligations in spec/tfm.allium.

use prelum_font_tfm::{Tag, Tfm, TfmError};

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_be_bytes());
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

/// A valid two-character font: chars 0 and 1, one width each, one parameter.
///
/// lf=32, lh=18, bc=0, ec=1, nw=2, nh=1, nd=1, ni=1, nl=0, nk=0, ne=0, np=1.
fn tiny() -> Vec<u8> {
    let mut b = vec![0u8; 32 * 4];
    for (i, v) in [32u16, 18, 0, 1, 2, 1, 1, 1, 0, 0, 0, 1].iter().enumerate() {
        put16(&mut b, i * 2, *v);
    }
    // Design size 10.0pt.
    put32(&mut b, 28, 10 << 20);
    // Character 0 points at width 0; character 1 at width 1.  Both have
    // tag 3 (no_tag).
    put32(&mut b, 96, 0x0000_0000);
    put32(&mut b, 100, 0x0100_0000);
    // width[0] = 0, width[1] = 0.5em.
    put32(&mut b, 104, 0);
    put32(&mut b, 108, 0x0008_0000);
    b
}

/// `tiny` with a ligature/kern table inserted before its parameter word.
fn tiny_with_ligkern(entries: &[[u8; 4]]) -> Vec<u8> {
    let mut b = tiny();
    let param = b[124..128].to_vec();
    b.truncate(124);
    for entry in entries {
        b.extend_from_slice(entry);
    }
    b.extend_from_slice(&param);
    put16(&mut b, 0, 32 + entries.len() as u16);
    put16(&mut b, 16, entries.len() as u16);
    b
}

#[test]
fn boundary_char_is_independent_of_the_left_boundary_program() {
    // TeX takes bchar from the first entry when its skip byte is 255, but
    // bch_label only from the last entry's skip byte (tex.web:11163-11173).
    let tfm = Tfm::parse(&tiny_with_ligkern(&[[255, 23, 0, 0]])).expect("valid TFM");
    assert_eq!(tfm.boundary_char(), Some(23));
    assert_eq!(tfm.boundary_label(), Some(0));

    let tfm =
        Tfm::parse(&tiny_with_ligkern(&[[255, 23, 0, 0], [128, 1, 0, 1]])).expect("valid TFM");
    assert_eq!(tfm.boundary_char(), Some(23));
    assert_eq!(tfm.boundary_label(), None);
}

fn cmr10() -> Option<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm");
    std::fs::read(path).ok()
}

// ---------------------------------------------------------------- sizes

#[test]
fn rule_success_the_sizes_describe_the_file() {
    let tfm = Tfm::parse(&tiny()).expect("the tiny file is valid");
    assert_eq!(tfm.first_char(), 0);
    assert_eq!(tfm.last_char(), 1);
}

#[test]
fn rule_failure_the_sizes_describe_the_file_1() {
    let mut b = tiny();
    put16(&mut b, 0, 31);
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::BadLength));

    // A file that is shorter than its own length field is rejected too.
    let short = &tiny()[..100];
    assert_eq!(Tfm::parse(short).err(), Some(TfmError::TooShort));

    // And an empty metric array is not a font.
    let mut b = tiny();
    put16(&mut b, 8, 0);
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::EmptyArray));
}

// ---------------------------------------------------------------- range

#[test]
fn rule_success_the_character_range_is_bounded() {
    // cmr10 has 0..127, and every code in it has a metric entry.
    let Some(bytes) = cmr10() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let tfm = Tfm::parse(&bytes).expect("cmr10 parses");
    assert_eq!((tfm.first_char(), tfm.last_char()), (0, 127));
    assert!(tfm.char_info(65).is_some());
    assert!(tfm.char_info(128).is_none());
}

#[test]
fn rule_failure_the_character_range_is_bounded_1() {
    let mut b = tiny();
    put16(&mut b, 4, 5);
    put16(&mut b, 6, 1);
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::BadCharacterRange));
}

// ---------------------------------------------------------------- design size

#[test]
fn rule_success_the_design_size_is_scaled_to_scaled_points() {
    let tfm = Tfm::parse(&tiny()).expect("valid");
    assert_eq!(tfm.design_size(), 655_360);
}

#[test]
fn rule_failure_the_design_size_is_scaled_to_scaled_points_1() {
    let mut b = tiny();
    put32(&mut b, 28, 0);
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::BadDesignSize));
}

// ---------------------------------------------------------------- metrics

#[test]
fn rule_success_a_metric_is_scaled_by_the_design_size() {
    // 0.5em at a 10pt design size is 5pt, and A in cmr10 is 491521sp.
    let tfm = Tfm::parse(&tiny()).expect("valid");
    assert_eq!(tfm.char_info(1).expect("char 1").width, 327_680);

    let Some(bytes) = cmr10() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let tfm = Tfm::parse(&bytes).expect("cmr10 parses");
    let a = tfm.char_info(65).expect("A");
    assert_eq!(a.width, 491_521);
    assert_eq!(a.height, 447_828);
    assert_eq!(a.depth, 0);
    assert_eq!(a.tag, Tag::Ligature);
    let f = tfm.char_info(102).expect("f");
    assert_eq!(f.width, 200_250);
    assert_eq!(f.italic, 50_973);
}

#[test]
fn rule_failure_a_metric_is_scaled_by_the_design_size_1() {
    // A fix_word whose first byte is neither 0 nor 255 is malformed.
    let mut b = tiny();
    b[108] = 1;
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::BadFixWord));

    // A metric index outside the array is too.
    let mut b = tiny();
    put32(&mut b, 100, 0x0200_0000);
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::BadMetricIndex));
}

// ---------------------------------------------------------------- parameters

#[test]
fn rule_success_the_parameters_are_padded_to_seven() {
    let tfm = Tfm::parse(&tiny()).expect("valid");
    assert_eq!(tfm.params(), &[0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn rule_failure_the_parameters_are_padded_to_seven_1() {
    // cmr10 has seven and they are scaled by the design size; the slant is
    // not (tex.web:11193).
    let Some(bytes) = cmr10() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let tfm = Tfm::parse(&bytes).expect("cmr10 parses");
    assert_eq!(
        tfm.params(),
        &[0, 218_453, 109_226, 72_818, 282_168, 655_361, 72_818]
    );
    assert_eq!(tfm.param(1), Some(218_453));
    assert_eq!(tfm.param(7), None);
}

// ---------------------------------------------------------------- ligatures

#[test]
fn rule_success_the_ligature_program_is_checked() {
    let Some(bytes) = cmr10() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let tfm = Tfm::parse(&bytes).expect("cmr10 parses");
    assert_eq!(tfm.lig_kern().len(), 88);
    assert_eq!(tfm.kerns().len(), 10);
    // The first entry of cmr10's program starts a kern for the next char.
    assert_eq!(tfm.lig_kern()[0].next(), 108);
}

#[test]
fn rule_failure_the_ligature_program_is_checked_1() {
    // A ligature tag with no program to point into is malformed.
    let mut b = tiny();
    put32(&mut b, 100, 0x0100_0105);
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::BadLigKern));
}

// ---------------------------------------------------------------- origin

#[test]
fn rule_success_the_first_metric_is_zero() {
    let tfm = Tfm::parse(&tiny()).expect("valid");
    assert_eq!(tfm.char_info(0).expect("char 0").width, 0);
}

#[test]
fn rule_failure_the_first_metric_is_zero_1() {
    // width[0] must be zero; a font whose origin is not zero is rejected.
    let mut b = tiny();
    put32(&mut b, 104, 0x0010_0000);
    assert_eq!(Tfm::parse(&b).err(), Some(TfmError::NonZeroOrigin));
}

// ---------------------------------------------------------------- writing

#[test]
fn a_table_writes_a_file_that_parses_back_to_itself() {
    let Some(bytes) = cmr10() else { return };
    let tfm = Tfm::parse(&bytes).expect("cmr10");
    let written = tfm.to_bytes();
    assert_eq!(Tfm::parse(&written).expect("written"), tfm);
    // The header is rebuilt, but its unused padding is not: cmr10 leaves a
    // non-zero byte in the tail of the family field, and that byte is not part
    // of the table.
    assert_eq!(written.len(), bytes.len());
}

#[test]
fn a_short_header_keeps_the_coding_scheme() {
    // tiny() has no header strings, so the writer emits the two-word header.
    let tfm = Tfm::parse(&tiny()).expect("valid");
    assert!(tfm.coding_scheme().is_empty());
    let written = tfm.to_bytes();
    let back = Tfm::parse(&written).expect("written");
    assert_eq!(back, tfm);
    assert_eq!(back.params().len(), 7);
}
