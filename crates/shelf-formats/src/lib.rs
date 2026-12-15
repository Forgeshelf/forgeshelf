//! Package header parsers (deb, rpm, Android and Alpine apk) and repository
//! metadata generators (apt, rpm, F-Droid, Alpine, pacman).
//!
//! Parsers read through a [`LadderReader`](shelf_core::range::LadderReader):
//! only the bytes holding the package metadata are fetched, never the
//! package payload.

pub mod alpine;
pub mod alpine_writer;
pub mod apk;
pub mod appimage;
pub mod apt;
pub mod arch;
pub mod arch_writer;
pub mod deb;
pub mod deb_writer;
pub mod environment;
mod error;
pub mod extract;
pub mod fdroid;
mod meta;
mod output;
pub mod recipe_layout;
pub mod recipe_preview;
pub mod rpm;
pub mod rpm_repo;
pub mod rpm_writer;

pub use error::FormatError;
pub use meta::{
    ALPINE_PARSER_VERSION, APK_PARSER_VERSION, APPIMAGE_PARSER_VERSION, ARCH_PARSER_VERSION,
    DEB_PARSER_VERSION, RPM_PARSER_VERSION, parse_package, parser_versions,
};
pub use output::File;
