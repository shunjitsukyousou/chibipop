//! These tests follow the text of a game from the screen to a character count.

use chibipop::geom::PhysRect;
use chibipop::hook::reading::{LineCounter, ScreenWatch, TextBox};
use chibipop::hook::HookConfig;
use std::time::{Duration, Instant};

const FIRST: &str = "「おはよう。今日は早いんだね」";
const SECOND: &str = "彼女は窓の外を静かに見ていた。";

#[test]
fn read_lines_count_once_and_skipped_lines_do_not_count() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut counter = LineCounter::default();
    assert_eq!(0, counter.read(FIRST, at(0)));
    assert_eq!(12, counter.read(SECOND, at(4000)));
    // One misread character is not a new line.
    assert_eq!(14, counter.read("彼女は窓の外を静かに見でいた。", at(8000)));
    assert_eq!(0, counter.settle(at(12_000)));
    // The user scrolls back, then skips one line.
    assert_eq!(0, counter.read(FIRST, at(13_000)));
    assert_eq!(0, counter.read("これは飛ばされた長い文章です。", at(17_000)));
    assert_eq!(0, counter.read("そして次の場面が始まった。", at(17_100)));
    assert_eq!(12, counter.settle(at(20_000)));
}

#[test]
fn text_that_grows_counts_only_the_new_part() {
    let start = Instant::now();
    let mut counter = LineCounter::default();
    counter.read(SECOND, start);
    assert_eq!(14, counter.settle(start + Duration::from_secs(4)));
    let page = format!("{SECOND}\n{FIRST}");
    counter.read(&page, start + Duration::from_secs(5));
    assert_eq!(12, counter.settle(start + Duration::from_secs(9)));
}

#[test]
fn a_text_box_follows_a_window_of_another_size() {
    let window = PhysRect { x: 100, y: 50, w: 1000, h: 500 };
    let drawn = PhysRect { x: 0, y: 450, w: 1100, h: 400 };
    let text_box = TextBox::from_drawing(drawn, window).unwrap();
    let larger = PhysRect { x: 0, y: 0, w: 2000, h: 1000 };
    assert_eq!(PhysRect { x: 0, y: 800, w: 2000, h: 200 }, text_box.on_screen(larger));
    assert!(TextBox::from_drawing(PhysRect { x: 0, y: 0, w: 50, h: 50 }, window).is_none());

    let mut config = HookConfig::default();
    config.set_text_box(r"C:\Game.exe", text_box);
    let saved: HookConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
    assert_eq!(config, saved);
    assert!(saved.game(r"c:\game.exe").unwrap().ocr_only);
}

#[test]
fn ocr_waits_until_the_text_stops() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let picture = |bright: usize| {
        (0..1000).flat_map(|i| [if i < bright { 255 } else { 0 }; 4]).collect::<Vec<u8>>()
    };
    let mut watch = ScreenWatch::default();
    assert!(!watch.ready(&picture(100), at(0)));
    assert!(!watch.ready(&picture(200), at(500)));
    assert!(watch.ready(&picture(200), at(1000)));
    // A blinking arrow is not new text.
    assert!(!watch.ready(&picture(202), at(1500)));
    // A moving background gets a slow read.
    let reads = (0..20).filter(|i| watch.ready(&picture(300 + i * 20), at(2000 + *i as u64 * 500))).count();
    assert!((1..=3).contains(&reads), "{reads}");
}
