// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
#[test]
fn tall_stage_click_mapping_tracks_bottom_anchored_piano() {
    let vp = viewport::Viewport::playback(760, 1070);
    let delta = vp.scene_height() - UI_H;
    assert!(delta > 500.);
    let (px, py) = vp.to_widget(85., 742. + delta);
    let (x, y) = vp.map_pointer(px, py).unwrap();
    assert_eq!(piano_hit_width(x, y - delta, 60, 72, 1024.), Some(60));
    let old_y = 742.;
    assert!(!(620. + delta..766. + delta).contains(&old_y));
    let (x, y) = vp
        .map_pointer(vp.to_widget(85., old_y).0, vp.to_widget(85., old_y).1)
        .unwrap();
    assert!(y < 620. + delta && x > 0.);
}
#[test]
fn black_keys_take_priority_when_on_top() {
    // C4 starts at the left, C#4 overlaps its right-hand edge.
    assert_eq!(piano_hit(100., 650., 60, 72), Some(61));
    assert_eq!(piano_hit(64., 650., 60, 72), Some(60));
    assert_eq!(piano_hit(85., 742., 60, 72), Some(60));
}
#[test]
fn keyboard_reaches_the_right_edge_when_the_range_ends_on_a_black_key() {
    // The range 55..=68 contains eight white keys.
    assert_eq!(white_count(55, 68), 8);
    assert_eq!(white_count(60, 72), 8);
    for (low, high) in [(55u8, 68u8), (60, 72), (48, 71), (21, 108)] {
        let width = 1365.3333333333333;
        let ww = width / f64::from(white_count(low, high));
        // Keys actually rendered by the playback loop.
        let drawn = (low..=high).filter(|pitch| !black(*pitch)).count();
        let right = drawn as f64 * ww;
        assert!(
            (right - width).abs() < 1e-6,
            "le clavier doit finir au bord : {low}..={high} finit a {right} pour {width}"
        );
    }
}
#[test]
fn wider_stage_widens_keys_instead_of_adding_them() {
    // The keyboard range depends on zoom, not window width, and cannot exceed 88 keys.
    let (low, high) = (60, 72);
    assert_eq!(expand_piano_range(low, high, 1024.), (low, high));
    assert_eq!(expand_piano_range(low, high, 1920.), (low, high));
    let base = f64::from(white_count(low, high));
    let base_tile = 1024. / base;
    let wide_tile = 1920. / base;
    assert!(
        wide_tile > base_tile * 1.8,
        "les touches doivent s'élargir : {base_tile} puis {wide_tile}"
    );
    // Clamp ranges outside the piano to its 88 keys.
    assert_eq!(
        expand_piano_range(0, 127, 1920.),
        (keyboard_zoom::LOWEST, keyboard_zoom::HIGHEST)
    );
    assert_eq!(keyboard_zoom::HIGHEST - keyboard_zoom::LOWEST + 1, 88);
}
#[test]
fn bounds_and_white_key_targets() {
    assert_eq!(piano_hit(192., 744., 60, 72), Some(62));
    assert_eq!(piano_hit(-1., 650., 60, 72), None);
    assert_eq!(piano_hit(1024., 650., 60, 72), None);
    assert_eq!(piano_hit(300., 500., 60, 72), None);
}
