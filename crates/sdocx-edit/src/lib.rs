//! Editable model, importer and writer for Samsung Notes `.sdocx` files.
//!
//! Reading and high-fidelity rendering use the [`sdocx`] crate. Writing is a Rust
//! port of the writer from the Dietrich project, extended so that untouched pages,
//! objects and media are copied from the source file byte for byte.

pub mod bin;
pub mod encode;
pub mod i18n;
pub mod import;
pub mod model;
pub mod render;
pub mod save;
mod templates;
pub mod text;
pub mod verify;
pub mod voice;

pub use import::{open, open_bytes};
pub use model::*;
pub use render::{
    BodyLine, PageSvg, Rasterizer, RenderMode, RgbaImage, export_pdf, render_pages, render_svgs,
    settle_text,
};
pub use save::{SaveReport, save, save_bytes};
pub use verify::{VerifyReport, verify_bytes};

fn file_error(e: &std::io::Error) -> String {
    i18n::fill(i18n::tr().file_error, &[e])
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", file_error(.0))]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Format(String),
    #[error("{}", i18n::tr().encrypted)]
    Encrypted,
}
