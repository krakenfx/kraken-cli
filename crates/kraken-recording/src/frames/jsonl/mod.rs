//! JSONL storage backend for market-data frames.

mod sink;
mod source;

pub use sink::TapeSink;
pub(crate) use sink::holds_frames;
pub use source::TapeSource;
