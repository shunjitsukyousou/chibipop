//! These tests follow the text of a game from the screen to a character count.

use chibipop::geom::{PhysPoint, PhysRect};
use chibipop::hook::reading::{Journal, LineCounter, LineKind, LookupCounter, ScreenWatch, TextBox};
use chibipop::hook::HookConfig;
use chibipop::text::exact::{is_furigana, Page, PageLine, PointedText};
use std::time::{Duration, Instant};

const FIRST: &str = "「おはよう。今日は早いんだね」";
const SECOND: &str = "彼女は窓の外を静かに見ていた。";

#[test]
fn read_lines_count_once_and_skipped_lines_do_not_count() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut counter = LineCounter::default();
    assert_eq!(0, counter.read(FIRST, false, at(0)));
    assert_eq!(12, counter.read(SECOND, false, at(4000)));
    // One misread character is not a new line.
    assert_eq!(14, counter.read("彼女は窓の外を静かに見でいた。", false, at(8000)));
    assert_eq!(0, counter.settle(at(12_000)));
    // The user scrolls back, then skips one line.
    assert_eq!(0, counter.read(FIRST, false, at(13_000)));
    assert_eq!(0, counter.read("これは飛ばされた長い文章です。", false, at(17_000)));
    assert_eq!(0, counter.read("そして次の場面が始まった。", false, at(17_100)));
    assert_eq!(12, counter.settle(at(20_000)));
}

#[test]
fn text_that_grows_counts_only_the_new_part() {
    let start = Instant::now();
    let mut counter = LineCounter::default();
    counter.read(SECOND, false, start);
    assert_eq!(14, counter.settle(start + Duration::from_secs(4)));
    let page = format!("{SECOND}\n{FIRST}");
    counter.read(&page, false, start + Duration::from_secs(5));
    assert_eq!(12, counter.settle(start + Duration::from_secs(9)));
}

#[test]
fn a_word_counts_one_time_for_each_line() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut counter = LookupCounter::default();
    assert!(!counter.see(Some("窓"), at(0)));
    // The pointer passed the first word.
    assert!(!counter.see(Some("静か"), at(300)));
    assert!(!counter.see(Some("静か"), at(700)));
    assert!(counter.see(Some("静か"), at(900)));
    assert!(!counter.see(Some("静か"), at(2000)));
    counter.see(None, at(3000));
    counter.see(Some("静か"), at(4000));
    assert!(!counter.see(Some("静か"), at(5000)), "the same line");
    counter.next_line();
    assert!(counter.see(Some("静か"), at(6000)));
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

#[test]
fn the_journal_keeps_lines_and_limits_a_pause() {
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let mut journal = Journal::default();
    let first = journal.add(LineKind::New, FIRST, at(0)).unwrap();
    let grown = journal.add(LineKind::Grown, &format!("{FIRST}{SECOND}"), at(2)).unwrap();
    assert_eq!(first.id, grown.id);
    assert_eq!(None, journal.add(LineKind::Same, FIRST, at(3)));
    journal.add(LineKind::New, SECOND, at(10));
    assert_eq!(2, journal.lines().len());
    assert_eq!(Duration::from_secs(100), journal.read_time(at(5000)));
}

#[test]
fn a_page_gives_the_exact_text_under_the_pointer() {
    let boxes = (0..15).map(|i| [10 + i * 20, 40, 20, 24]).collect();
    let page = Page { lines: vec![PageLine { text: SECOND.into(), boxes }], vertical: false };
    let origin = PhysPoint { x: 1000, y: 500 };
    let PointedText::Text(found) = page.at(PhysPoint { x: 1075, y: 550 }, origin) else {
        panic!("the pointer is on a character");
    };
    assert_eq!((3, Some(PhysRect { x: 1070, y: 540, w: 20, h: 24 })), (found.at, found.anchor()));
    assert_eq!(SECOND, found.sentence());
    assert_eq!(PointedText::Blank, page.at(PhysPoint { x: 1075, y: 700 }, origin));
}

#[test]
fn an_exact_line_that_repeats_a_part_is_new() {
    let counter = {
        let mut counter = LineCounter::default();
        counter.read("「そうだね、もう行こう」", true, Instant::now());
        counter
    };
    assert_eq!(LineKind::New, counter.kind("「もう行こう」", true));
    assert_eq!(LineKind::Grown, counter.kind("「そうだね、もう行こう」と言った", true));
}

#[test]
fn furigana_is_found_by_its_size_in_rows_and_columns() {
    let rect = |w, h| PhysRect { x: 0, y: 0, w, h };
    assert!(is_furigana(rect(12, 14), rect(24, 26)));
    assert!(is_furigana(rect(14, 12), rect(26, 24)));
    // A narrow letter and a character without a box stay in the text.
    assert!(!is_furigana(rect(6, 26), rect(24, 26)));
    assert!(!is_furigana(rect(0, 0), rect(24, 26)));
}
