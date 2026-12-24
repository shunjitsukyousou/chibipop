//! Holds text that a program supplies with its place on the screen.
//!
//! A lookup of this text needs no OCR.

use super::layout::{Orientation, Resolved, TextGeom};
use super::{sentence, TextSpan};
use crate::geom::{PhysPoint, PhysRect};
use serde::{Deserialize, Serialize};

/// The exact text under the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactText {
    pub text: String,
    /// The number of characters before the pointer.
    pub at: usize,
    /// The boxes from the pointed character onward. The list can end early.
    pub boxes: Vec<PhysRect>,
    pub vertical: bool,
}

/// The answer of a program about one point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointedText {
    /// The point shows no text, so OCR must not run.
    Blank,
    Text(ExactText),
}

impl ExactText {
    fn byte_offset(&self) -> usize {
        self.text.char_indices().nth(self.at).map_or(self.text.len(), |(at, _)| at)
    }

    pub fn sentence(&self) -> &str {
        let at = self.byte_offset();
        let start = self.text[..at].rfind('\n').map_or(0, |found| found + 1);
        let end = self.text[at..].find('\n').map_or(self.text.len(), |found| at + found);
        sentence::cut_sentence(&self.text[start..end], at - start)
    }

    pub fn anchor(&self) -> Option<PhysRect> {
        self.boxes.first().copied()
    }

    pub(crate) fn resolve(&self) -> Option<Resolved> {
        let anchor = self.anchor()?;
        let mut geom = Vec::with_capacity(self.boxes.len() + 1);
        geom.push(TextGeom { char_count: self.at, rect: anchor });
        geom.extend(self.boxes.iter().map(|&rect| TextGeom { char_count: 1, rect }));
        Some(Resolved {
            span: TextSpan {
                text: self.text.clone(),
                cursor_byte_offset: self.byte_offset(),
                anchor,
                geom,
                candidates: Vec::new(),
            },
            orientation: if self.vertical { Orientation::Vertical } else { Orientation::Horizontal },
        })
    }
}

/// Returns true for a character of furigana beside text of the size of `base`.
/// Furigana has about half the size, in a row or in a column.
pub fn is_furigana(found: PhysRect, base: PhysRect) -> bool {
    let size = |rect: PhysRect| rect.w.max(rect.h);
    found.w > 0 && found.h > 0 && size(found) * 10 < size(base) * 7
}

/// One visible line of the text window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageLine {
    pub text: String,
    /// The left, top, width, and height of each character inside the window.
    pub boxes: Vec<[i32; 4]>,
}

/// The visible text of the text window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub lines: Vec<PageLine>,
    pub vertical: bool,
}

impl Page {
    /// Finds the text at a point. `origin` is the corner of the window on the screen.
    pub fn at(&self, point: PhysPoint, origin: PhysPoint) -> PointedText {
        let on_screen = |[x, y, w, h]: [i32; 4]| PhysRect { x: x + origin.x, y: y + origin.y, w, h };
        for line in &self.lines {
            if let Some(at) = line.boxes.iter().position(|&found| on_screen(found).contains(point)) {
                return PointedText::Text(ExactText {
                    text: line.text.clone(),
                    at,
                    boxes: line.boxes[at..].iter().map(|&found| on_screen(found)).collect(),
                    vertical: self.vertical,
                });
            }
        }
        PointedText::Blank
    }
}
