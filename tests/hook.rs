//! Checks how hooked text is chosen, cleaned, and joined with OCR.

use anyhow::Context;
use chibipop::hook::pe::find_export;
use chibipop::hook::{clean, place_in_line, HookKey, Picker};

fn key(code: &str) -> HookKey {
    HookKey { code: code.into(), ..Default::default() }
}

#[test]
fn a_line_is_cleaned_without_harm_to_real_repeats() {
    assert_eq!("今日はいい天気", clean("今今日日ははいいいい天天気気"));
    assert_eq!("学校に行く。", clean("学校に行く。学校に行く。学校に行く。\n"));
    assert_eq!("はははは", clean("はははは"));
    assert_eq!("いろいろあった", clean("いろいろあった"));
}

#[test]
fn the_stream_that_matches_the_screen_is_chosen_after_two_lines_and_kept() {
    let mut picker = Picker::default();
    for (id, code) in [(1, "noise"), (2, "name"), (3, "text")] {
        picker.created(id, key(code), code.into());
    }
    let mut show = |line: &str, screen: &str| {
        picker.text(1, "設定画面の文字列データ");
        picker.text(2, "太郎");
        assert_eq!(None, picker.text(3, line));
        picker.compare(screen)
    };
    assert_eq!(None, show("宿舎に帰ることにした。", "メニュー\n太郎\n宿含に帰ることにした。"));
    assert_eq!(Some(key("text")), show("明日は早く起きよう。", "太郎\n明日は早く起きよう。"));
    assert_eq!(Some("おやすみなさい".into()), picker.text(3, "おやすみなさい"));
    assert!(!picker.needs_screen());

    let mut later = Picker::new(Some(key("text")));
    later.created(9, key("text"), "text".into());
    assert_eq!(Some("続きから".into()), later.text(9, "続きから"));
}

#[test]
fn a_misread_character_finds_its_place_in_the_hooked_line() {
    let line = "昨日、私は宿舎に帰ることにした。";
    assert_eq!(Some(5), place_in_line("私は宿含に帰る", 2, line));
    assert_eq!(Some(6), place_in_line("私は宿含に帰る", 3, line));
    assert_eq!(Some(5), place_in_line("昨日私は宿舎に", 4, line));
    assert_eq!(Some(6), place_in_line("倉に帰る", 0, line));
    assert_eq!(Some(14), place_in_line("ことにしだ", 4, line));
    assert_eq!(None, place_in_line("ファイルを開く", 2, line));
    assert_eq!(None, place_in_line("", 0, line));
}

#[test]
fn an_export_is_found_by_its_exact_name() {
    let mut image = vec![0u8; 0x400];
    let mut put = |at: usize, bytes: &[u8]| image[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"MZ");
    put(0x3C, &0x80u32.to_le_bytes());
    put(0x80, b"PE\0\0");
    put(0x98, &0x10Bu16.to_le_bytes());
    put(0x98 + 96, &0x200u32.to_le_bytes());
    for (field, value) in [(24, 2u32), (28, 0x240), (32, 0x250), (36, 0x260)] {
        put(0x200 + field, &value.to_le_bytes());
    }
    put(0x240, &[0x11u32.to_le_bytes(), 0x22u32.to_le_bytes()].concat());
    put(0x250, &[0x300u32.to_le_bytes(), 0x320u32.to_le_bytes()].concat());
    put(0x260, &[1, 0, 0, 0]);
    put(0x300, b"LoadLibraryExW\0");
    put(0x320, b"LoadLibraryW\0");
    let read = |at: u64, len: usize| {
        let at = (at - 0x7700_0000) as usize;
        image.get(at..at + len).map(<[u8]>::to_vec).context("outside the image")
    };
    assert_eq!(0x7700_0011, find_export(0x7700_0000, "LoadLibraryW", read).unwrap());
    assert_eq!(0x7700_0022, find_export(0x7700_0000, "LoadLibraryExW", read).unwrap());
    assert!(find_export(0x7700_0000, "LoadLibrary", read).is_err());
}

#[test]
fn a_saved_stream_without_text_starts_a_new_search() {
    let key = |code: &str| HookKey { code: code.into(), context: 0, subcontext: 0 };
    let mut picker = Picker::new(Some(key("old")));
    picker.created(1, key("old"), "old".into());
    picker.created(2, key("new"), "new".into());
    assert_eq!(Some(1), picker.chosen());
    for number in 0..29 {
        picker.text(2, &format!("彼女は窓の外を見ていた{number}"));
    }
    assert_eq!(Some(1), picker.chosen());
    picker.text(2, "そして次の場面が始まった。");
    assert_eq!(None, picker.chosen());
    assert!(picker.needs_screen());
}
