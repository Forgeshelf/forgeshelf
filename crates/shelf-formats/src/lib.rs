//! Package header parsers (deb, rpm, apk) and repository metadata
//! generators (apt, rpm, F-Droid).
//!
//! Parsers read through a [`LadderReader`](shelf_core::range::LadderReader):
//! only the bytes holding the package metadata are fetched, never the
//! package payload.

pub mod deb;
mod error;
pub mod rpm;

pub use error::FormatError;
