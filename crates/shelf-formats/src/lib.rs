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

/// Path suffixes of the indexes listing package files, in every format.
pub fn index_suffixes() -> Vec<String> {
    vec![
        "/Packages".into(),
        "-primary.xml.gz".into(),
        format!("/{}.db", arch::REPO),
        "/packages.json".into(),
        "index-v2.json".into(),
        "index.json".into(),
    ]
}

/// The SHA-256 of every package the index at `path` (see
/// [`index_suffixes`]) lists; None if it cannot be read.
pub fn listed_hashes(path: &str, bytes: &[u8]) -> Option<Vec<String>> {
    if path.ends_with("/Packages") {
        Some(apt::listed_hashes(bytes).map(str::to_owned).collect())
    } else if path.ends_with("-primary.xml.gz") {
        rpm_repo::listed_hashes(bytes)
    } else if path.ends_with(&format!("/{}.db", arch::REPO)) {
        arch::listed_hashes(bytes)
    } else if path.ends_with("/packages.json") {
        alpine::listed_hashes(bytes)
    } else if path.ends_with("index-v2.json") {
        fdroid::listed_hashes(bytes)
    } else {
        appimage::listed_hashes(bytes)
    }
}
