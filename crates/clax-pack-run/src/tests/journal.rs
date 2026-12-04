//! The places and seeds of inner calls (sections 8.6 and 8.9).

use crate::{INNER_SEQ, MAX_OUTER_SEQ, inner_seq, seed_of};

#[test]
fn inner_places_lie_in_their_range() {
    assert_eq!(INNER_SEQ, 1 << 52);
    assert_eq!(inner_seq(0, &[1]), Some((1 << 52) + (1 << 24)));
    assert_eq!(
        inner_seq(3, &[2, 7]),
        Some((1 << 52) + (3 << 32) + (2 << 24) + (7 << 16))
    );
    assert_eq!(
        inner_seq(MAX_OUTER_SEQ, &[255, 255, 255, 255]),
        Some((1 << 53) - 1)
    );
    // The first place under one outer call is above the last under the
    // one before it.
    assert!(inner_seq(1, &[1]).unwrap() > inner_seq(0, &[255, 255, 255, 255]).unwrap());
}

#[test]
fn places_outside_the_encoding_are_none() {
    assert_eq!(inner_seq(-1, &[1]), None);
    assert_eq!(inner_seq(MAX_OUTER_SEQ + 1, &[1]), None);
    assert_eq!(inner_seq(0, &[]), None);
    assert_eq!(inner_seq(0, &[0]), None);
    assert_eq!(inner_seq(0, &[1, 0]), None);
    assert_eq!(inner_seq(0, &[1, 1, 1, 1, 1]), None);
}

#[test]
fn the_seed_is_the_first_four_bytes_of_the_op_id_s_sha256() {
    // SHA-256("bot:r1:2:3") starts 0x6fdf_1e89.
    assert_eq!(seed_of("bot:r1:2:3"), 1_876_893_321);
    assert_ne!(seed_of("bot:r1:2:4"), seed_of("bot:r1:2:3"));
}
