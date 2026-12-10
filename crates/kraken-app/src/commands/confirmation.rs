//! The question an invocation must have answered yes before it runs.

use crate::{cli::AppContext, errors::Result};

/// What a leaf asks before it runs, worded from its own arguments.
pub(crate) struct Confirmation {
    question: String,
}

impl Confirmation {
    pub(crate) fn new(question: impl Into<String>) -> Self {
        Self {
            question: question.into(),
        }
    }

    pub(super) fn ask(self, ctx: &AppContext) -> Result<()> {
        ctx.confirm_destructive(&self.question)
    }
}
