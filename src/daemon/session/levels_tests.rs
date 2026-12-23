//! Tests for the sound levels.

use super::*;

#[test]
fn levels_throttle_and_normalize() {
    let t0 = Instant::now();
    let mut l = Levels::default();
    let loud = [0.5f32, 0.0].repeat(100); // mic loud, system silent
    assert!(l.feed(&loud, t0).is_none());
    assert!(l.feed(&loud, t0 + Duration::from_millis(100)).is_none());
    let v = l.feed(&loud, t0 + Duration::from_millis(250)).unwrap();
    assert_eq!(v["mic"], 1.0);
    assert_eq!(v["system"], 0.0);
    assert!(l.feed(&loud, t0 + Duration::from_millis(300)).is_none());
}
