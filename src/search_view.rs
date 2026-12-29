//! Dictionary and sentence search for the shared Svelte UI.

use crate::config::{is_chinese, ResolvedConfig};
use crate::dict::gloss::{render_html, RoleFilter, Selection};
use crate::dict::pitch::{marked_morae, Position};
use crate::lookup::deconj::Deconjugator;
use crate::lookup::enabled::EnabledDictionary;
use crate::lookup::engine::LookupEngine;
use crate::lookup::model::Dictionary;
use crate::lookup::rules::load_rules;
use crate::lookup::sqlite::SqliteDictionary;
use crate::present::{self, Card};
use crate::anki;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

const NO_DICT_ERROR: &str = "No dictionary database built yet. Add dictionaries first.";

#[derive(Debug, Clone, Serialize)]
pub struct SearchDefinitionDto {
    pub dict_name: String,
    pub glosses: Vec<String>,
    pub glosses_html: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchCardDto {
    pub expression: String,
    pub reading: Option<String>,
    pub pitch: Vec<u8>,
    pub pitch_html: Option<String>,
    pub frequency: Option<String>,
    pub tags: Vec<String>,
    pub definitions: Vec<SearchDefinitionDto>,
    pub inflections: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResultDto {
    pub query: String,
    pub cards: Vec<SearchCardDto>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SentenceTokenDto {
    pub surface: String,
    pub start: usize,
    pub end: usize,
    pub has_hits: bool,
    pub reading: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SentenceSearchDto {
    pub text: String,
    pub tokens: Vec<SentenceTokenDto>,
    pub selected_index: Option<usize>,
    pub cards: Vec<SearchCardDto>,
    pub error: Option<String>,
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn pitch_html(card: &Card) -> Option<String> {
    let reading = card
        .reading
        .as_deref()
        .filter(|r| !r.is_empty())
        .or_else(|| card.written.as_deref().filter(|w| !w.is_empty()))?;
    if card.pitch.is_empty() {
        return None;
    }
    let items: String = card
        .pitch
        .iter()
        .map(|row| {
            let marked: String = marked_morae(reading, &row.accent.position)
                .into_iter()
                .map(|mora| {
                    let style = match (mora.high, mora.fall) {
                        (true, true) => Some("border-top:1px solid currentColor;border-right:1px solid currentColor"),
                        (true, false) => Some("border-top:1px solid currentColor"),
                        (false, true) => Some("border-right:1px solid currentColor"),
                        (false, false) => None,
                    };
                    let text = escape_html(mora.mora.text);
                    match style {
                        Some(s) => format!("<span style=\"{s}\">{text}</span>"),
                        None => text,
                    }
                })
                .collect();
            let sources = row
                .dicts
                .iter()
                .map(|d| escape_html(d))
                .collect::<Vec<_>>()
                .join(" \u{b7} ");
            format!(
                "<li><span style=\"display:inline-block;white-space:nowrap\">{marked}</span> \
                 <span style=\"opacity:0.6\">{sources}</span></li>"
            )
        })
        .collect();
    Some(format!("<ol style=\"margin:2px 0 2px 20px;padding:0\">{items}</ol>"))
}

fn card_to_dto(card: &Card) -> SearchCardDto {
    let (expression, reading) = match (&card.written, &card.reading) {
        (Some(w), r) => (w.clone(), r.clone()),
        (None, Some(r)) => (r.clone(), None),
        (None, None) => (String::new(), None),
    };
    let pitch = card
        .pitch
        .iter()
        .filter_map(|row| match row.accent.position {
            Position::Downstep(n) => u8::try_from(n).ok(),
            Position::Pattern(_) => None,
        })
        .collect();
    let pitch_html = pitch_html(card);
    let frequency = card.freq.map(|n| n.to_string());
    let definitions = card
        .blocks
        .iter()
        .map(|block| SearchDefinitionDto {
            dict_name: block.dict_name.clone(),
            glosses: block.glosses().map(ToOwned::to_owned).collect(),
            glosses_html: block
                .entries
                .iter()
                .flat_map(|entry| render_html(&entry.doc, Selection::Whole, RoleFilter::CARD))
                .collect(),
        })
        .collect();
    SearchCardDto {
        expression,
        reading,
        pitch,
        pitch_html,
        frequency,
        tags: card.pos.clone(),
        definitions,
        inflections: card.inflections.clone(),
    }
}

fn is_separator(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '、' | '。' | '「' | '」' | '『' | '』' | '！' | '？' | '…' | '（' | '）' | '・'
        )
}

fn advance_chars(s: &str, count: usize) -> usize {
    s.char_indices()
        .nth(count)
        .map_or(s.len(), |(idx, _)| idx)
}

/// Runs a dictionary lookup for `query`.
pub fn search_dictionary(
    dict_path: &Path,
    cfg: &ResolvedConfig,
    query: String,
) -> Result<SearchResultDto, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(SearchResultDto {
            query,
            cards: Vec::new(),
            error: None,
        });
    }
    if !dict_path.is_file() {
        return Ok(SearchResultDto {
            query,
            cards: Vec::new(),
            error: Some(NO_DICT_ERROR.to_string()),
        });
    }

    let dictionary = SqliteDictionary::open(dict_path).map_err(|e| format!("{e:#}"))?;
    let rules = load_rules(None).map_err(|e| format!("{e:#}"))?;
    let engine = LookupEngine::new(Deconjugator::new(rules));
    let all_dicts = dictionary.dicts().map_err(|e| format!("{e:#}"))?;
    let present_cfg = cfg.present_config();
    let enabled = EnabledDictionary::new(&dictionary, &all_dicts, &present_cfg);
    let hits = engine
        .run_for(&enabled, trimmed, is_chinese(&cfg.ocr.language))
        .map_err(|e| format!("{e:#}"))?;
    let presentation = present::build_chosen(trimmed, &hits, &all_dicts, &present_cfg, &dictionary)
        .map_err(|e| format!("{e:#}"))?;
    let cards = presentation.all_cards.iter().map(card_to_dto).collect();
    Ok(SearchResultDto {
        query,
        cards,
        error: None,
    })
}

/// Segments `text` and returns cards for `token_index`.
pub fn search_sentence(
    dict_path: &Path,
    cfg: &ResolvedConfig,
    text: String,
    token_index: Option<usize>,
) -> Result<SentenceSearchDto, String> {
    if text.trim().is_empty() {
        return Ok(SentenceSearchDto {
            text,
            tokens: Vec::new(),
            selected_index: None,
            cards: Vec::new(),
            error: None,
        });
    }
    if !dict_path.is_file() {
        return Ok(SentenceSearchDto {
            text,
            tokens: Vec::new(),
            selected_index: None,
            cards: Vec::new(),
            error: Some(NO_DICT_ERROR.to_string()),
        });
    }

    let dictionary = SqliteDictionary::open(dict_path).map_err(|e| format!("{e:#}"))?;
    let rules = load_rules(None).map_err(|e| format!("{e:#}"))?;
    let engine = LookupEngine::new(Deconjugator::new(rules));
    let all_dicts = dictionary.dicts().map_err(|e| format!("{e:#}"))?;
    let present_cfg = cfg.present_config();
    let enabled = EnabledDictionary::new(&dictionary, &all_dicts, &present_cfg);
    let chinese = is_chinese(&cfg.ocr.language);

    let mut tokens = Vec::new();
    let mut selected_index: Option<usize> = None;
    let mut cards: Vec<SearchCardDto> = Vec::new();
    let mut pos = 0;

    while pos < text.len() {
        let rest = &text[pos..];
        let Some(first_ch) = rest.chars().next() else {
            break;
        };
        let idx = tokens.len();
        if is_separator(first_ch) {
            let end = pos + first_ch.len_utf8();
            tokens.push(SentenceTokenDto {
                surface: text[pos..end].to_string(),
                start: pos,
                end,
                has_hits: false,
                reading: None,
            });
            pos = end;
            continue;
        }

        let hits = engine.run_for(&enabled, rest, chinese).map_err(|e| format!("{e:#}"))?;
        let presentation = present::build(&hits, &all_dicts, &present_cfg, &dictionary);
        if let Some(top) = presentation.top.as_ref().or_else(|| presentation.all_cards.first()) {
            let match_chars = top.match_len.max(1);
            let span_len = advance_chars(rest, match_chars);
            let end = pos + span_len;
            tokens.push(SentenceTokenDto {
                surface: text[pos..end].to_string(),
                start: pos,
                end,
                has_hits: true,
                reading: top.reading.clone(),
            });
            let want_cards = match token_index {
                Some(target) => idx == target,
                None => selected_index.is_none(),
            };
            if want_cards {
                selected_index = Some(idx);
                cards = presentation.all_cards.iter().map(card_to_dto).collect();
            }
            pos = end;
        } else {
            let end = pos + first_ch.len_utf8();
            tokens.push(SentenceTokenDto {
                surface: text[pos..end].to_string(),
                start: pos,
                end,
                has_hits: false,
                reading: None,
            });
            pos = end;
        }
    }

    if let Some(idx) = token_index {
        if idx < tokens.len() {
            selected_index = Some(idx);
        }
    }

    Ok(SentenceSearchDto {
        text,
        tokens,
        selected_index,
        cards,
        error: None,
    })
}

/// Returns the note fields of one search card.
pub fn card_fields(
    expression: &str,
    reading: Option<String>,
    sentence: Option<String>,
    glossary: String,
    glossary_html: String,
) -> HashMap<String, String> {
    let reading = reading.unwrap_or_default();
    let furigana = if !reading.is_empty() && reading != expression {
        format!("{expression}[{reading}]")
    } else {
        expression.to_string()
    };
    let mut fields = HashMap::from([
        ("expression".to_string(), expression.to_string()),
        ("reading".to_string(), reading),
        ("furigana".to_string(), furigana),
        ("glossary".to_string(), glossary.clone()),
        ("glossary_html".to_string(), glossary_html.clone()),
        ("main_definition".to_string(), glossary),
        ("main_definition_html".to_string(), glossary_html),
    ]);
    if let Some(sentence) = sentence.filter(|v| !v.is_empty()) {
        fields.insert("sentence".to_string(), sentence);
    }
    fields
}

/// Turns the result of one Anki write into the text for the card.
pub fn describe_write(result: anyhow::Result<anki::WriteResult>) -> Result<String, String> {
    match result {
        Ok(anki::WriteResult::Added(_)) => Ok("Added to Anki".to_string()),
        Ok(anki::WriteResult::Updated(_)) => Ok("Updated in Anki".to_string()),
        Err(e) => Err(format!("{e:#}")),
    }
}
