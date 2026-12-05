//! Package header parsers (deb, rpm, apk) and repository metadata
//! generators (apt, rpm, F-Droid).
//!
//! Parsers read through a [`LadderReader`](shelf_core::range::LadderReader):
//! only the bytes holding the package metadata are fetched, never the
//! package payload.

pub mod apt;
pub mod deb;
mod error;
mod meta;
mod output;
pub mod rpm;
pub mod rpm_repo;

pub use error::FormatError;
pub use meta::{DEB_PARSER_VERSION, RPM_PARSER_VERSION, parse_package, parser_versions};
pub use output::File;
