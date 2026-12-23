//! One entry point for every format: parse a package header into what the
//! `package_meta` store keeps.

use shelf_core::model::PackageFormat;
use shelf_core::package::{PackageSummary, ParsedMeta, ParserVersions};
use shelf_core::range::{LadderReader, RangeReader};

use crate::{FormatError, alpine, apk, appimage, arch, deb, rpm};

/// Bump after a parser change that alters its output: every package of
/// the format is parsed again.
pub const DEB_PARSER_VERSION: u32 = 1;
pub const RPM_PARSER_VERSION: u32 = 1;
pub const APK_PARSER_VERSION: u32 = 2;
pub const ALPINE_PARSER_VERSION: u32 = 2;
pub const ARCH_PARSER_VERSION: u32 = 2;
pub const APPIMAGE_PARSER_VERSION: u32 = 1;

/// Formats with a parser, and their current versions.
pub fn parser_versions() -> ParserVersions {
    ParserVersions(vec![
        (PackageFormat::Deb, DEB_PARSER_VERSION),
        (PackageFormat::Rpm, RPM_PARSER_VERSION),
        (PackageFormat::Apk, APK_PARSER_VERSION),
        (PackageFormat::Alpine, ALPINE_PARSER_VERSION),
        (PackageFormat::Arch, ARCH_PARSER_VERSION),
        (PackageFormat::AppImage, APPIMAGE_PARSER_VERSION),
    ])
}

/// Parses the header of a package of `format`, `size` bytes long. deb and
/// rpm headers are at the start of the file; an APK is read from its end.
/// Returns the metadata and the number of requests made.
pub async fn parse_package<R: RangeReader + ?Sized>(
    format: PackageFormat,
    inner: Box<R>,
    size: u64,
) -> (Result<ParsedMeta, FormatError>, u32) {
    if format == PackageFormat::Apk {
        let counting = Counting::new(inner);
        let result = apk::read_manifest(&counting, size)
            .await
            .map(|m| ParsedMeta {
                summary: PackageSummary {
                    name: m.package_name.clone(),
                    version: m.version(),
                    arch: m.arch(),
                },
                data: to_json(&m),
            });
        return (result, counting.requests());
    }
    let mut reader = LadderReader::new(inner);
    let result = parse_prefix(format, &mut reader, size).await;
    (result, reader.requests())
}

/// Counts the requests made through a reader.
struct Counting<R: ?Sized> {
    requests: std::sync::atomic::AtomicU32,
    inner: Box<R>,
}

impl<R: RangeReader + ?Sized> Counting<R> {
    fn new(inner: Box<R>) -> Self {
        Self {
            requests: std::sync::atomic::AtomicU32::new(0),
            inner,
        }
    }

    fn requests(&self) -> u32 {
        self.requests.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[async_trait::async_trait]
impl<R: RangeReader + ?Sized> RangeReader for Counting<R> {
    async fn read_at(
        &self,
        offset: u64,
        len: u64,
    ) -> Result<Vec<u8>, shelf_core::range::RangeError> {
        self.requests
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.read_at(offset, len).await
    }
}

async fn parse_prefix<R: RangeReader + ?Sized>(
    format: PackageFormat,
    reader: &mut LadderReader<R>,
    size: u64,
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
        PackageFormat::Alpine => {
            let package = alpine::read_package(reader, size).await?;
            let summary = PackageSummary {
                name: package.name.clone(),
                version: package.version.clone(),
                arch: package.arch.clone(),
            };
            Ok(ParsedMeta {
                summary,
                data: to_json(&package),
            })
        }
        PackageFormat::Arch => {
            let package = arch::read_package(reader, size).await?;
            let summary = PackageSummary {
                name: package.name.clone(),
                version: package.version.clone(),
                arch: package.arch.clone(),
            };
            Ok(ParsedMeta {
                summary,
                data: to_json(&package),
            })
        }
        PackageFormat::AppImage => {
            let header = appimage::read_header(reader, size).await?;
            // Name and version come from the file name, at publication.
            let summary = PackageSummary {
                name: String::new(),
                version: String::new(),
                arch: header.arch.clone(),
            };
            Ok(ParsedMeta {
                summary,
                data: to_json(&header),
            })
        }
        PackageFormat::Apk => unreachable!("APKs are read from their end"),
        PackageFormat::Raw => Err(FormatError::Unsupported(
            "a raw asset is not a package".into(),
        )),
    }
}

fn to_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("parser output serializes to JSON")
}
