//! Finds exact text under the pointer in the text window and in browsers.

use chibipop::controller::RequestId;
use chibipop::geom::{PhysPoint, PhysRect};
use chibipop::text::exact::{is_furigana, ExactText, Page, PointedText};
use chibipop::worker::{Trigger, TriggerKind};
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationTextPattern, IUIAutomationTextRange,
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character,
    TextUnit_Paragraph, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};

const BROWSERS: [&str; 10] = [
    "chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe",
    "zen.exe", "librewolf.exe", "floorp.exe", "thorium.exe",
];
/// The longest wait for a browser before OCR answers.
const BROWSER_MS: u32 = 200;
const BEFORE: i32 = 200;
const AFTER: i32 = 200;
/// The characters on each side with a check for furigana.
const CHECKED: usize = 40;
/// The longest time for these checks.
const CHECK_LIMIT: Duration = Duration::from_millis(120);

type LastSentence = Arc<Mutex<Option<(PhysRect, String)>>>;

struct Ask {
    trigger: Trigger,
    point: PhysPoint,
}

/// Gives each hover its exact text before the Worker gets it.
pub struct TextUnderPointer {
    page: Option<(usize, Page)>,
    browser: mpsc::Sender<Ask>,
    last: LastSentence,
    known: Option<(usize, bool)>,
}

fn window_at(point: PhysPoint) -> HWND {
    // SAFETY: both calls take plain values. A missing window gives null.
    unsafe { GetAncestor(WindowFromPoint(POINT { x: point.x, y: point.y }), GA_ROOT) }
}

impl TextUnderPointer {
    pub fn new(worker: mpsc::Sender<Trigger>) -> Self {
        let (browser, asks) = mpsc::channel();
        let last = LastSentence::default();
        let shared = last.clone();
        std::thread::spawn(move || serve(&asks, &worker, &shared));
        TextUnderPointer { page: None, browser, last, known: None }
    }

    /// Takes the visible text of the text window.
    pub fn set_page(&mut self, window: usize, page: Page) {
        self.page = Some((window, page));
    }

    /// Returns true while the pointer is over the text window.
    pub fn over_page(&self, point: PhysPoint) -> bool {
        self.page.as_ref().is_some_and(|(window, _)| window_at(point).0 as usize == *window)
    }

    /// Sends one hover to the Worker with the best text source.
    pub fn send(
        &mut self,
        id: RequestId,
        mut hover: chibipop::worker::Hover,
        browser_ocr: bool,
        worker: &mpsc::Sender<Trigger>,
    ) {
        let point = hover.at;
        let window = window_at(point);
        if let Some((_, page)) = self.page.as_ref().filter(|(page, _)| *page == window.0 as usize) {
            let mut origin = POINT::default();
            // SAFETY: `origin` is a live value. A closed window fails the call.
            let _ = unsafe { ClientToScreen(window, &mut origin) };
            let found = page.at(point, PhysPoint { x: origin.x, y: origin.y });
            remember(&self.last, Some(&found));
            hover.exact = Some(found);
        } else if !browser_ocr && self.is_browser(window) {
            let trigger = Trigger { kind: TriggerKind::Hover(hover), id };
            let _ = self.browser.send(Ask { trigger, point });
            return;
        } else {
            remember(&self.last, None);
        }
        let _ = worker.send(Trigger { kind: TriggerKind::Hover(hover), id });
    }

    /// Returns the sentence of the last exact text when `anchor` shows it.
    pub fn sentence(&self, anchor: PhysRect) -> Option<String> {
        let last = self.last.lock().ok()?;
        last.as_ref().filter(|(shown, _)| *shown == anchor).map(|(_, sentence)| sentence.clone())
    }

    fn is_browser(&mut self, window: HWND) -> bool {
        let key = window.0 as usize;
        if let Some((_, browser)) = self.known.filter(|(known, _)| *known == key) {
            return browser;
        }
        let browser = crate::foreground::program_of(window).is_some_and(|path| {
            let name = Path::new(&path).file_name().map(|name| name.to_string_lossy().to_lowercase());
            name.is_some_and(|name| BROWSERS.contains(&name.as_str()))
        });
        self.known = Some((key, browser));
        browser
    }
}

fn remember(last: &LastSentence, found: Option<&PointedText>) {
    if let Ok(mut last) = last.lock() {
        *last = match found {
            Some(PointedText::Text(text)) => {
                text.anchor().map(|anchor| (anchor, text.sentence().to_string()))
            }
            _ => None,
        };
    }
}

/// A slow browser must not delay the input hooks, so this thread asks it.
fn serve(asks: &mpsc::Receiver<Ask>, worker: &mpsc::Sender<Trigger>, last: &LastSentence) {
    // SAFETY: this thread initializes COM for itself and keeps it until the process ends.
    let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok();
    let automation = started.and_then(|()| {
        // SAFETY: COM is ready on this thread, and the interface stays on it.
        unsafe {
            let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            automation.SetConnectionTimeout(BROWSER_MS)?;
            automation.SetTransactionTimeout(BROWSER_MS)?;
            Ok(automation)
        }
    }).inspect_err(|error| eprintln!("chibipop: reading browser text is unavailable: {error}")).ok();
    while let Ok(mut ask) = asks.recv() {
        // Only the newest pointer position matters.
        while let Ok(newer) = asks.try_recv() {
            ask = newer;
        }
        let found = automation.as_ref().and_then(|automation| {
            // SAFETY: the interface belongs to this thread.
            unsafe { browser_text(automation, ask.point) }.ok().flatten()
        }).map(PointedText::Text);
        remember(last, found.as_ref());
        if let TriggerKind::Hover(hover) = &mut ask.trigger.kind {
            // Without text, OCR can still read a picture on the page.
            hover.exact = found;
        }
        if worker.send(ask.trigger).is_err() {
            return;
        }
    }
}

/// # Safety
/// COM must be ready on this thread, and `automation` must belong to it.
unsafe fn browser_text(
    automation: &IUIAutomation2,
    point: PhysPoint,
) -> windows::core::Result<Option<ExactText>> {
    // SAFETY: each interface stays on this thread and lives through its calls.
    unsafe {
        let at = POINT { x: point.x, y: point.y };
        let walker = automation.ControlViewWalker()?;
        let mut element = automation.ElementFromPoint(at)?;
        let mut pattern = None;
        for _ in 0..12 {
            if element.CurrentIsPassword()?.as_bool() {
                return Ok(None);
            }
            pattern = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok();
            if pattern.is_some() {
                break;
            }
            let Ok(parent) = walker.GetParentElement(&element) else { break };
            element = parent;
        }
        let Some(pattern) = pattern else { return Ok(None) };
        let Some((character, first)) = character_at(&pattern.RangeFromPoint(at)?, point)? else {
            return Ok(None);
        };

        let before = character.Clone()?;
        before.ExpandToEnclosingUnit(TextUnit_Paragraph)?;
        let after = before.Clone()?;
        before.MoveEndpointByRange(TextPatternRangeEndpoint_End, &character, TextPatternRangeEndpoint_Start)?;
        after.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &character, TextPatternRangeEndpoint_Start)?;
        // A long paragraph is cut from its start, so the near text stays.
        let before = before.GetText(-1)?.to_string();
        let skip = before.chars().count().saturating_sub(BEFORE as usize);
        let before: String = before.chars().skip(skip).collect();
        let after = after.GetText(AFTER)?.to_string();
        if after.trim().is_empty() {
            return Ok(None);
        }

        let end = Instant::now() + CHECK_LIMIT;
        let mut boxes = vec![first];
        let mut kept: String = after.chars().take(1).collect();
        let forward = walk(&character, 1, after.chars().skip(1), first, end)?;
        for &(c, found) in &forward.kept {
            kept.push(c);
            boxes.push(found);
        }
        kept.extend(after.chars().skip(1 + forward.seen));
        let after = kept;
        let backward = walk(&character, -1, before.chars().rev(), first, end)?;
        let far = before.chars().count() - backward.seen;
        let before: String = before.chars().take(far)
            .chain(backward.kept.iter().rev().map(|&(c, _)| c)).collect();
        let vertical = matches!(boxes[..], [a, b, ..] if b.y > a.y && (b.x - a.x).abs() < a.w / 2);
        Ok(Some(ExactText { at: before.chars().count(), text: before + &after, boxes, vertical }))
    }
}

#[derive(Default)]
struct Walk {
    /// The characters without furigana, from the nearest one.
    kept: Vec<(char, PhysRect)>,
    seen: usize,
}

/// Reads the boxes of the next characters and drops furigana.
///
/// # Safety
/// COM must be ready on this thread, and `from` must belong to it.
unsafe fn walk(
    from: &IUIAutomationTextRange,
    step: i32,
    text: impl Iterator<Item = char>,
    base: PhysRect,
    end: Instant,
) -> windows::core::Result<Walk> {
    let mut walk = Walk::default();
    // SAFETY: the range stays on this thread and lives through its calls.
    unsafe {
        let range = from.Clone()?;
        for c in text.take(CHECKED) {
            if c == '\n' || Instant::now() >= end || range.Move(TextUnit_Character, step)? != step {
                break;
            }
            // Some characters take two steps. The boxes then no longer fit the text.
            if range.GetText(2)? != c.to_string().as_str() {
                break;
            }
            let Some(found) = bounds(&range)? else { break };
            walk.seen += 1;
            if !is_furigana(found, base) {
                walk.kept.push((c, found));
            }
        }
    }
    Ok(walk)
}

/// Finds the character that contains the point. A browser gives the nearest gap,
/// which can be on either side of it.
///
/// # Safety
/// COM must be ready on this thread, and `gap` must belong to it.
unsafe fn character_at(
    gap: &IUIAutomationTextRange,
    point: PhysPoint,
) -> windows::core::Result<Option<(IUIAutomationTextRange, PhysRect)>> {
    // SAFETY: each range stays on this thread and lives through its calls.
    unsafe {
        for step in [0, -1] {
            let range = gap.Clone()?;
            range.ExpandToEnclosingUnit(TextUnit_Character)?;
            if step != 0 && range.Move(TextUnit_Character, step)? != step {
                continue;
            }
            if let Some(found) = bounds(&range)?.filter(|found| found.contains(point)) {
                return Ok(Some((range, found)));
            }
        }
        Ok(None)
    }
}

/// # Safety
/// COM must be ready on this thread, and `range` must belong to it.
unsafe fn bounds(range: &IUIAutomationTextRange) -> windows::core::Result<Option<PhysRect>> {
    // SAFETY: `rectangle_array` takes the array that this call gives to its caller.
    unsafe { Ok(crate::action::selected_text::rectangle_array(range.GetBoundingRectangles()?)) }
}
