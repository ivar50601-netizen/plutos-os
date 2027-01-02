//! Pikko's internal document format family: documents, workbooks and decks,
//! one container, one validator. Shared by agentd, the export helper and the apps.

pub mod container;
pub mod deck;
pub mod doc;
pub mod editing;
pub mod sheet;
pub mod validate;

pub use container::{Body, Container, Kind, load, load_body, save};
pub use deck::{Deck, Layout, Slide, Theme};
pub use doc::{Align, AssetId, Block, Document, Font, Page, Rgb, Run};
pub use sheet::{
    CellEntry, Chart, ChartKind, ChartSpot, NumFmt, Series, Sheet, Workbook, free_chart_spot,
    settle_charts,
};
pub use validate::{ALLOWED_FUNCTIONS, normalize_formula, validate, validate_cell_input};

use std::fmt;

pub const FORMAT_VERSION: u32 = 1;

pub const MAX_BODY_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_ASSET_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_UNPACKED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_BLOCKS: usize = 5000;
pub const MAX_TABLE_CELLS: usize = 10_000;
pub const MAX_CELLS: usize = 200_000;
pub const MAX_SLIDES: usize = 200;
pub const MAX_IMAGE_PIXELS: u64 = 20_000_000;

/// Every message is plain words, fit to show a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocError {
    TooBig(&'static str),
    Malformed(String),
    Refused(String),
}

impl fmt::Display for DocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocError::TooBig(what) => write!(f, "This file is too big: {what}."),
            DocError::Malformed(why) => {
                write!(f, "This file is damaged or not a Plutos file: {why}.")
            }
            DocError::Refused(why) => write!(f, "This file was refused: {why}."),
        }
    }
}

impl std::error::Error for DocError {}
