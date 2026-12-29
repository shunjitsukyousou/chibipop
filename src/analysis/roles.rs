//! Describes each word of analyzed screen text.

use super::{Analysis, Morpheme, PartOfSpeech};
use crate::geom::PhysRect;
use crate::text::layout::OcrLine;
use std::ops::Range;

/// The width of an underline in pixels.
const STROKE: i32 = 3;

/// The color group of a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Noun,
    Verb,
    Adjective,
    Adverb,
    Particle,
    Auxiliary,
    Other,
}

/// One word, its color group, and its description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub range: Range<usize>,
    pub group: Group,
    pub text: String,
}

/// The place of one character in the joined text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub range: Range<usize>,
    pub rect: PhysRect,
    pub line: usize,
    pub vertical: bool,
}

/// One part of a word on one line of the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub word: usize,
    pub area: PhysRect,
    pub underline: PhysRect,
}

fn group(pos: PartOfSpeech) -> Group {
    match pos {
        PartOfSpeech::Noun | PartOfSpeech::ProperNoun | PartOfSpeech::Pronoun => Group::Noun,
        PartOfSpeech::Verb => Group::Verb,
        PartOfSpeech::Adjective | PartOfSpeech::AdjectivalNoun | PartOfSpeech::Adnominal => {
            Group::Adjective
        }
        PartOfSpeech::Adverb => Group::Adverb,
        PartOfSpeech::Particle => Group::Particle,
        PartOfSpeech::AuxiliaryVerb => Group::Auxiliary,
        _ => Group::Other,
    }
}

fn function(morpheme: &Morpheme) -> &'static str {
    let has = |label: &str| morpheme.labels.iter().any(|l| l == label);
    match morpheme.pos {
        PartOfSpeech::Particle if has("格助詞") => "case particle",
        PartOfSpeech::Particle if has("係助詞") => "topic or focus particle",
        PartOfSpeech::Particle if has("接続助詞") => "conjunctive particle",
        PartOfSpeech::Particle if has("終助詞") => "sentence-ending particle",
        PartOfSpeech::Particle if has("連体化") => "particle that links nouns",
        PartOfSpeech::Particle if has("副助詞") => "adverbial particle",
        PartOfSpeech::Particle if has("並立助詞") => "listing particle",
        PartOfSpeech::Particle => "particle",
        PartOfSpeech::Verb if has("接尾") => "verb suffix",
        PartOfSpeech::Verb if has("非自立") => "helper verb",
        PartOfSpeech::Verb => "verb",
        PartOfSpeech::Noun => "noun",
        PartOfSpeech::ProperNoun => "name",
        PartOfSpeech::Pronoun => "pronoun",
        PartOfSpeech::AuxiliaryVerb => "auxiliary",
        PartOfSpeech::Adjective => "i-adjective",
        PartOfSpeech::AdjectivalNoun => "na-adjective",
        PartOfSpeech::Adverb => "adverb",
        PartOfSpeech::Adnominal => "pre-noun modifier",
        PartOfSpeech::Conjunction => "conjunction",
        PartOfSpeech::Prefix => "prefix",
        PartOfSpeech::Suffix => "suffix",
        PartOfSpeech::Interjection => "interjection",
        PartOfSpeech::Filler => "filler",
        PartOfSpeech::Symbol | PartOfSpeech::Other => "other",
    }
}

fn describe_part(part: &Morpheme) -> String {
    let mut out = part.surface.clone();
    if part.lemma != part.surface {
        out.push_str(&format!(" ← {}", part.lemma));
    }
    out.push_str(&format!(": {}", function(part)));
    if let Some(inflection) = part.inflection.as_ref().filter(|i| !i.form.is_empty()) {
        out.push_str(&format!(" ({})", inflection.form));
    }
    out
}

/// Describes the words of an analysis. Punctuation gets no Role.
pub fn describe(analysis: &Analysis) -> Vec<Role> {
    analysis.words.iter().filter_map(|word| {
        let parts: Vec<&Morpheme> = analysis.morphemes.iter()
            .filter(|m| m.range.start >= word.start && m.range.end <= word.end)
            .collect();
        let head = parts.iter().find(|m| m.pos != PartOfSpeech::Prefix).or(parts.first())?;
        if head.pos == PartOfSpeech::Symbol {
            return None;
        }
        Some(Role {
            range: word.clone(),
            group: group(head.pos),
            text: parts.iter().map(|part| describe_part(part)).collect::<Vec<_>>().join("\r\n"),
        })
    }).collect()
}

/// Joins the lines, so that a word can continue on the next line.
/// Each character gets an equal part of its OCR box.
pub fn glyphs(lines: &[OcrLine]) -> (String, Vec<Glyph>) {
    let mut text = String::new();
    let mut out = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let Some(bounds) = line.words.iter().map(|w| w.rect).reduce(union) else {
            continue;
        };
        let chars: usize = line.words.iter().map(|w| w.text.chars().count()).sum();
        let vertical = chars > 1 && bounds.h > bounds.w;
        for word in &line.words {
            let count = word.text.chars().count() as i32;
            for (i, c) in word.text.chars().enumerate() {
                let (i, r) = (i as i32, word.rect);
                let cut = |length: i32, i: i32| length * i / count;
                let rect = if vertical {
                    PhysRect { y: r.y + cut(r.h, i), h: cut(r.h, i + 1) - cut(r.h, i), ..r }
                } else {
                    PhysRect { x: r.x + cut(r.w, i), w: cut(r.w, i + 1) - cut(r.w, i), ..r }
                };
                let start = text.len();
                text.push(c);
                out.push(Glyph { range: start..text.len(), rect, line: at, vertical });
            }
        }
    }
    (text, out)
}

/// Returns the screen parts of each word.
pub fn marks(roles: &[Role], glyphs: &[Glyph]) -> Vec<Mark> {
    let mut out = Vec::new();
    for (word, role) in roles.iter().enumerate() {
        let inside: Vec<&Glyph> = glyphs.iter()
            .filter(|g| g.range.start >= role.range.start && g.range.end <= role.range.end)
            .collect();
        for part in inside.chunk_by(|a, b| a.line == b.line) {
            let Some(area) = part.iter().map(|g| g.rect).reduce(union) else { continue };
            // A gap separates the lines of adjacent words.
            let underline = if part[0].vertical {
                PhysRect { x: area.x + area.w, y: area.y + 1, w: STROKE, h: (area.h - 2).max(1) }
            } else {
                PhysRect { x: area.x + 1, y: area.y + area.h, w: (area.w - 2).max(1), h: STROKE }
            };
            out.push(Mark { word, area, underline });
        }
    }
    out
}

fn union(a: PhysRect, b: PhysRect) -> PhysRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    PhysRect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
}
