//! This action reads the text of a selected region for the sentence analysis.

use super::ocr_clipboard::read_region;
use super::{Action, ActionContext, ActionOutcome, AppState};
use anyhow::Result;

pub struct AnalyzeSentenceAction;

impl Action for AnalyzeSentenceAction {
    fn name(&self) -> &str {
        "analyze-sentence"
    }

    fn is_available(&self, _state: &AppState) -> bool {
        true
    }

    fn execute(&mut self, ctx: &mut ActionContext) -> Result<ActionOutcome> {
        let Some((region, mut lines)) = read_region(ctx)? else {
            return Ok(ActionOutcome::Cancelled);
        };
        for word in lines.iter_mut().flat_map(|line| &mut line.words) {
            word.rect = word.rect.scaled_down(crate::text::UPSCALE);
            word.rect.x += region.x;
            word.rect.y += region.y;
        }
        Ok(ActionOutcome::LinesCaptured { lines })
    }
}
