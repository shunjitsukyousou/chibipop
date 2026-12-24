//! Checks how a page-reading engine answers many hovers with one request.

use anyhow::Result;
use chibipop::geom::{PhysPoint, PhysRect};
use chibipop::text::layout::{CaptureSize, OcrLine, OcrWord};
use chibipop::text::{CaptureMask, Frame, OcrEngine, RegionCapture, SettingsSnapshot, TextSource};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const SCREEN: PhysRect = PhysRect { x: 0, y: 0, w: 800, h: 600 };

struct Screen(Rc<RefCell<Vec<u8>>>);

impl RegionCapture for Screen {
    fn grab(&mut self, region: PhysRect) -> Result<Frame> {
        assert_eq!(SCREEN, region, "a page read covers the display");
        Ok(Frame { buf: self.0.borrow().clone(), w: region.w, h: region.h,
            source: "test", fallback: None, unchanged: false })
    }

    fn bounds_containing(&self, _: PhysPoint) -> PhysRect {
        SCREEN
    }
}

struct Remote(Rc<Cell<usize>>);

impl OcrEngine for Remote {
    fn recognise(&self, _: &[u8], _: i32, _: i32) -> Result<Vec<OcrLine>> {
        self.0.set(self.0.get() + 1);
        let word = |text: &str, x, y| OcrWord { text: text.into(), rect: PhysRect { x, y, w: 40, h: 40 }, candidates: Vec::new() };
        Ok(vec![
            OcrLine { words: vec![word("宿", 100, 100), word("舎", 140, 100)] },
            OcrLine { words: vec![word("学", 100, 400), word("校", 140, 400)] },
        ])
    }

    fn set_language(&mut self, _: &str) {}
    fn name(&self) -> &str { "remote" }
    fn provides_geometry(&self) -> bool { true }
    fn reads_page(&self) -> bool { true }
}

#[test]
fn one_request_answers_hovers_until_the_text_under_the_pointer_changes() {
    let pixels = Rc::new(RefCell::new(vec![0u8; (SCREEN.w * SCREEN.h * 4) as usize]));
    let requests = Rc::new(Cell::new(0));
    let settings = SettingsSnapshot { max_passes: 1, upscale: 2, prefer_vertical: false,
        capture: CaptureSize { w: 500, h: 100 }, scan_alphanumeric: true, discard_furigana: true };
    let mut source = TextSource::new(
        Box::new(Screen(pixels.clone())), Box::new(Remote(requests.clone())), settings);
    let mut read = |x, y| source.resolve_at_tiled(PhysPoint { x, y }, CaptureMask::NONE)
        .unwrap().map(|found| found.span.text[found.span.cursor_byte_offset..].to_string());

    assert_eq!(Some("宿舎".into()), read(110, 120));
    assert_eq!(Some("舎".into()), read(150, 120));
    assert_eq!(Some("学校".into()), read(110, 420));
    assert_eq!(1, requests.get());

    let paint = |x: i32, y: i32| for row in y..y + 20 {
        let at = ((row * SCREEN.w + x) * 4) as usize;
        pixels.borrow_mut()[at..at + 80].fill(255);
    };
    paint(200, 110);
    read(110, 420);
    assert_eq!(1, requests.get(), "a change far from the pointer needs no request");
    read(110, 120);
    assert_eq!(2, requests.get());
}
