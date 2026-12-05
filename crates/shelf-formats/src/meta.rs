//! One entry point for every format: parse a package header into what the
//! `package_meta` store keeps.

use shelf_core::model::PackageFormat;
use shelf_core::package::{PackageSummary, ParsedMeta, ParserVersions};
use shelf_core::range::{LadderReader, RangeReader};

use crate::{FormatError, deb, rpm};

/// Bump after a parser change that alters its output: every package of
/// the format is parsed again.
pub const DEB_PARSER_VERSION: u32 = 1;
pub const RPM_PARSER_VERSION: u32 = 1;

/// Formats with a parser, and their current versions. F-Droid APKs come
/// with phase 6.
pub fn parser_versions() -> ParserVersions {
    ParserVersions(vec![
        (PackageFormat::Deb, DEB_PARSER_VERSION),
        (PackageFormat::Rpm, RPM_PARSER_VERSION),
    ])
}

/// Parses the header of a package of `format`.
pub async fn parse_package<R: RangeReader + ?Sized>(
    format: PackageFormat,
    reader: &mut LadderReader<R>,
) -> Result<ParsedMeta, FormatError> {
    match format {
        PackageFormat::Deb => {
            let control = deb::read_control(reader).await?;
            let summary = PackageSummary {
                name: control.package().to_owned(),
                version: control.version().to_owned(),
                arch: control.architecture().to_owned(),
            };
            Ok(ParsedMeta {
                summary,
                data: to_json(&control),
            })
        }
        PackageFormat::Rpm => {
            let header = rpm::read_header(reader).await?;
            let epoch = header.epoch.map(|e| format!("{e}:")).unwrap_or_default();
            let summary = PackageSummary {
                name: header.name.clone(),
                version: format!("{epoch}{}-{}", header.version, header.release),
                arch: header.arch.clone(),
            };
            Ok(ParsedMeta {
                summary,
                data: to_json(&header),
            })
        }
        PackageFormat::Apk => Err(FormatError::Unsupported(
            "Android packages are not parsed yet".into(),
        )),
    }
}

fn to_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("parser output serializes to JSON")
}
