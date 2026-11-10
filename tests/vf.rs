//! Virtual font parsing, checked against a hand-built file.
//!
//! Test names follow the obligations in spec/vf.allium.

use prelum_font_tfm::vf::VirtualFont;

/// The `pre` every virtual font starts with: the identifier, a one-byte
/// comment, the checksum and the design size.
fn pre() -> Vec<u8> {
    let mut b = vec![247, 202, 1]; // pre, id, comment length
    b.push(b'X'); // the comment
    b.extend_from_slice(&[0; 4]); // checksum
    b.extend_from_slice(&0x000A_0000u32.to_be_bytes()); // design size, 10pt
    b
}

/// `fnt_def1` for `index`, naming `name`, with no area.
fn font_def(index: u8, name: &str) -> Vec<u8> {
    let mut b = vec![243, index];
    b.extend_from_slice(&[0; 4]); // checksum
    b.extend_from_slice(&0x000A_0000u32.to_be_bytes()); // scaled size
    b.extend_from_slice(&0x000A_0000u32.to_be_bytes()); // design size
    b.push(0); // area length
    b.push(name.len() as u8);
    b.extend_from_slice(name.as_bytes());
    b
}

/// One short character record: the packet that draws `code`.
fn char_record(code: u8, packet: &[u8]) -> Vec<u8> {
    let mut b = vec![packet.len() as u8, code];
    b.extend_from_slice(&[0; 3]); // TFM width
    b.extend_from_slice(packet);
    b
}

/// A whole file: `pre`, the records, `post`.
fn file(records: &[Vec<u8>]) -> Vec<u8> {
    let mut b = pre();
    for record in records {
        b.extend_from_slice(record);
    }
    b.push(248); // post
    b
}

#[test]
fn rule_success_the_header_says_it_is_a_virtual_font() {
    assert!(VirtualFont::parse(&file(&[])).is_some());

    // A `pre` is not enough: the identifier that follows says which format.
    let mut wrong = file(&[]);
    wrong[0] = 246;
    assert!(VirtualFont::parse(&wrong).is_none());

    let mut newer = file(&[]);
    newer[1] = 203;
    assert!(VirtualFont::parse(&newer).is_none());
}

#[test]
fn rule_success_a_font_definition_names_a_base_font() {
    let vf = VirtualFont::parse(&file(&[font_def(0, "ptmb8r")])).expect("a virtual font");
    assert_eq!(vf.fonts, vec![b"ptmb8r".to_vec()]);

    // The index is where the name lives, and a gap is a gap.
    let vf = VirtualFont::parse(&file(&[font_def(0, "cmr10"), font_def(1, "ptmb8r")]))
        .expect("a virtual font");
    assert_eq!(vf.fonts, vec![b"cmr10".to_vec(), b"ptmb8r".to_vec()]);
}

#[test]
fn rule_success_a_character_record_names_a_glyph_in_a_base_font() {
    // Virtual code 84 (`T`) is base code 65 (`A`): the two fonts encode
    // the same character at different codes, and the packet is what says
    // so.  `fnt_num_0` selects base font 0, `set_char_65` draws it.
    let vf = VirtualFont::parse(&file(&[
        font_def(0, "ptmb8r"),
        char_record(84, &[171, 65]),
    ]))
    .expect("a virtual font");
    assert_eq!(vf.glyph(84), Some((&b"ptmb8r"[..], 65)));
    assert_eq!(vf.glyph(65), None);
}

#[test]
fn rule_success_a_packet_that_sets_no_character_has_no_glyph() {
    // `set_rule` (132) and its eight bytes draw a box, not a character.
    let vf = VirtualFont::parse(&file(&[
        font_def(0, "ptmb8r"),
        char_record(65, &[132, 0, 0, 0, 1, 0, 0, 0, 1]),
    ]))
    .expect("a virtual font");
    assert_eq!(vf.glyph(65), None);
}
