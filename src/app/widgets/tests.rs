use super::{fit, viewport_start};

#[test]
fn truncation_respects_display_width_and_sanitizes_controls() {
    assert_eq!(fit("a界xyz", 4), "a界…");
    assert_eq!(fit("a\nb", 3), "a b");
    assert_eq!(fit("hello", 0), "");
}

#[test]
fn viewport_projection_stays_bounded() {
    assert_eq!(viewport_start(500, 1_000, 20), 490);
    assert_eq!(viewport_start(999, 1_000, 20), 980);
}
