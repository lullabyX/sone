pub mod catalog;
pub mod engine;
pub mod filter;
pub mod hub;
pub mod lists;
pub mod output;
pub mod parse;
pub mod sources;
pub mod store;
pub mod watch;

use serde::{Deserialize, Serialize};

/// `key` identifies the hardware, `name` is what people see.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct OutputId {
    pub key: String,
    pub name: String,
}

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct UndoToken(u64);

#[derive(Clone, PartialEq, Debug, thiserror::Error, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EqError {
    #[error("the output isn't known")]
    NoOutput,
    #[error("no such headphones")]
    UnknownModel,
    #[error("no such preset")]
    UnknownPreset,
    #[error("the output uses another preset by now")]
    PresetSwitched,
    #[error("only your own presets can be changed this way")]
    NotOwn,
    #[error("this preset has nothing to go back to")]
    NoOriginal,
    #[error("a preset can have at most {max} filters")]
    TooManyBands { max: usize },
    #[error("a filter is outside the supported range")]
    BandOutOfRange,
    #[error("the text has no filters")]
    NothingToRead,
    #[error("the text is too long")]
    TextTooLong,
    /// `line` starts at 1. `text` is what it says, shortened.
    #[error("line {line} can't be read")]
    UnreadableLine { line: usize, text: String },
    #[error("couldn't load the headphone lists")]
    ListsUnavailable,
    #[error("couldn't download the preset")]
    PresetUnavailable,
}
