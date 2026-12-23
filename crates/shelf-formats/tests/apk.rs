//! APK parsing on APKs built here: ZIP, binary XML manifest and APK
//! Signing Block written by hand, as the Android build tools would.

use std::io::Write;

use sha2::{Digest, Sha256};
use shelf_core::model::PackageFormat;
use shelf_formats::apk::read_manifest;

// --- Android binary XML writer ---------------------------------------

struct Axml {
    strings: Vec<String>,
    /// Resource ids of the first strings (attribute names).
    ids: Vec<u32>,
    body: Vec<u8>,
}

enum V<'a> {
    Str(&'a str),
    Int(u32),
    Ref(u32),
}

impl Axml {
    /// `attributes`: names with a framework resource id come first in the
    /// pool, as aapt2 lays them out.
    fn new(attributes: &[(&str, u32)]) -> Self {
        Self {
            strings: attributes.iter().map(|(n, _)| (*n).to_owned()).collect(),
            ids: attributes.iter().map(|(_, id)| *id).collect(),
            body: Vec::new(),
        }
    }

    fn idx(&mut self, s: &str) -> u32 {
        if let Some(i) = self.strings.iter().position(|x| x == s) {
            return i as u32;
        }
        self.strings.push(s.to_owned());
        (self.strings.len() - 1) as u32
    }

    fn start(&mut self, name: &str, attrs: &[(&str, V)]) {
        let name = self.idx(name);
        let mut encoded = Vec::new();
        for (attr, value) in attrs {
            let a = self.idx(attr);
            let (raw, ty, data) = match value {
                V::Str(s) => {
                    let i = self.idx(s);
                    (i, 0x03u8, i)
                }
                V::Int(n) => (u32::MAX, 0x10, *n),
                V::Ref(r) => (u32::MAX, 0x01, *r),
            };
            encoded.extend(u32::MAX.to_le_bytes()); // namespace
            encoded.extend(a.to_le_bytes());
            encoded.extend(raw.to_le_bytes());
            encoded.extend(8u16.to_le_bytes());
            encoded.push(0);
            encoded.push(ty);
            encoded.extend(data.to_le_bytes());
        }
        let size = 16 + 20 + encoded.len();
        self.body.extend(0x0102u16.to_le_bytes());
        self.body.extend(16u16.to_le_bytes());
        self.body.extend((size as u32).to_le_bytes());
        self.body.extend(1u32.to_le_bytes()); // line
        self.body.extend(u32::MAX.to_le_bytes()); // comment
        self.body.extend(u32::MAX.to_le_bytes()); // ns
        self.body.extend(name.to_le_bytes());
        self.body.extend(20u16.to_le_bytes()); // attributeStart
        self.body.extend(20u16.to_le_bytes()); // attributeSize
        self.body.extend((attrs.len() as u16).to_le_bytes());
        self.body.extend([0u8; 6]);
        self.body.extend(encoded);
    }

    fn end(&mut self, name: &str) {
        let name = self.idx(name);
        self.body.extend(0x0103u16.to_le_bytes());
        self.body.extend(16u16.to_le_bytes());
        self.body.extend(24u32.to_le_bytes());
        self.body.extend(1u32.to_le_bytes());
        self.body.extend(u32::MAX.to_le_bytes());
        self.body.extend(u32::MAX.to_le_bytes());
        self.body.extend(name.to_le_bytes());
    }

    fn finish(self) -> Vec<u8> {
        let pool = pool(&self.strings);
        let mut map = Vec::new();
        map.extend(0x0180u16.to_le_bytes());
        map.extend(8u16.to_le_bytes());
        map.extend(((8 + 4 * self.ids.len()) as u32).to_le_bytes());
        for id in &self.ids {
            map.extend(id.to_le_bytes());
        }

        let total = 8 + pool.len() + map.len() + self.body.len();
        let mut out = Vec::new();
        out.extend(0x0003u16.to_le_bytes());
        out.extend(8u16.to_le_bytes());
        out.extend((total as u32).to_le_bytes());
        out.extend(pool);
        out.extend(map);
        out.extend(self.body);
        out
    }
}

/// A UTF-16 string pool chunk.
fn pool(strings: &[String]) -> Vec<u8> {
    {
        let mut data = Vec::new();
        let mut offsets = Vec::new();
        for s in strings {
            offsets.push(data.len() as u32);
            let units: Vec<u16> = s.encode_utf16().collect();
            data.extend((units.len() as u16).to_le_bytes());
            for u in units {
                data.extend(u.to_le_bytes());
            }
            data.extend([0, 0]);
        }
        while data.len() % 4 != 0 {
            data.push(0);
        }
        let header = 28;
        let strings_start = header + 4 * strings.len();
        let mut pool = Vec::new();
        pool.extend(0x0001u16.to_le_bytes());
        pool.extend((header as u16).to_le_bytes());
        pool.extend(((strings_start + data.len()) as u32).to_le_bytes());
        pool.extend((strings.len() as u32).to_le_bytes());
        pool.extend(0u32.to_le_bytes()); // styles
        pool.extend(0u32.to_le_bytes()); // flags: UTF-16
        pool.extend((strings_start as u32).to_le_bytes());
        pool.extend(0u32.to_le_bytes());
        for o in offsets {
            pool.extend(o.to_le_bytes());
        }
        pool.extend(data);
        pool
    }
}

/// A resources.arsc with, in package 0x7f: type 1 entry 0 (the icon) as an
/// hdpi and an xxxhdpi PNG and an anydpi adaptive icon; type 2 entry 0 as
/// a reference to it.
fn resource_table() -> Vec<u8> {
    let paths: Vec<String> = [
        "res/mipmap-hdpi-v4/ic_launcher.png",
        "res/mipmap-xxxhdpi-v4/ic_launcher.png",
        "res/mipmap-anydpi-v26/ic_launcher.xml",
    ]
    .map(String::from)
    .to_vec();
    let type_chunk = |type_id: u8, density: u16, data_type: u8, data: u32| {
        let header_size: u16 = 20 + 64;
        let mut c = Vec::new();
        c.extend(0x0201u16.to_le_bytes());
        c.extend(header_size.to_le_bytes());
        c.extend((u32::from(header_size) + 4 + 16).to_le_bytes());
        c.push(type_id);
        c.push(0); // flags
        c.extend(0u16.to_le_bytes());
        c.extend(1u32.to_le_bytes()); // entry count
        c.extend((u32::from(header_size) + 4).to_le_bytes()); // entries start
        let mut config = vec![0u8; 64];
        config[..4].copy_from_slice(&64u32.to_le_bytes());
        config[14..16].copy_from_slice(&density.to_le_bytes());
        c.extend(config);
        c.extend(0u32.to_le_bytes()); // entry 0 at offset 0
        c.extend(8u16.to_le_bytes()); // entry size
        c.extend(0u16.to_le_bytes()); // flags
        c.extend(0u32.to_le_bytes()); // key
        c.extend(8u16.to_le_bytes()); // value size
        c.push(0);
        c.push(data_type);
        c.extend(data.to_le_bytes());
        c
    };
    let types = [
        type_chunk(1, 240, 0x03, 0),
        type_chunk(1, 640, 0x03, 1),
        type_chunk(1, 0xfffe, 0x03, 2),
        type_chunk(2, 0, 0x01, 0x7f01_0000),
    ]
    .concat();
    let mut package = Vec::new();
    package.extend(0x0200u16.to_le_bytes());
    package.extend(288u16.to_le_bytes());
    package.extend(((288 + types.len()) as u32).to_le_bytes());
    package.extend(0x7fu32.to_le_bytes());
    package.extend([0u8; 256]); // name
    package.extend([0u8; 20]); // type and key string pools: unused here
    package.extend(types);
    let strings = pool(&paths);
    let mut table = Vec::new();
    table.extend(0x0002u16.to_le_bytes());
    table.extend(12u16.to_le_bytes());
    table.extend(((12 + strings.len() + package.len()) as u32).to_le_bytes());
    table.extend(1u32.to_le_bytes());
    table.extend(strings);
    table.extend(package);
    table
}

fn manifest(obfuscated: bool) -> Vec<u8> {
    // Obfuscated: meaningless names, only the resource ids tell.
    let names = |n: &'static str| -> &'static str {
        if !obfuscated {
            return n;
        }
        match n {
            "versionCode" => "a",
            "versionName" => "b",
            "minSdkVersion" => "c",
            "targetSdkVersion" => "d",
            "name" => "e",
            "label" => "f",
            _ => "g",
        }
    };
    let mut x = Axml::new(&[
        (names("versionCode"), 0x0101_021b),
        (names("versionName"), 0x0101_021c),
        (names("minSdkVersion"), 0x0101_020c),
        (names("targetSdkVersion"), 0x0101_0270),
        (names("name"), 0x0101_0003),
        (names("label"), 0x0101_0001),
        (names("icon"), 0x0101_0002),
    ]);
    x.start(
        "manifest",
        &[
            (names("versionCode"), V::Int(42)),
            (names("versionName"), V::Str("1.4.2")),
            ("package", V::Str("org.example.tool")),
        ],
    );
    x.start(
        "uses-sdk",
        &[
            (names("minSdkVersion"), V::Int(24)),
            (names("targetSdkVersion"), V::Int(35)),
        ],
    );
    x.end("uses-sdk");
    for p in [
        "android.permission.INTERNET",
        "android.permission.CAMERA",
        "android.permission.INTERNET",
    ] {
        x.start("uses-permission", &[(names("name"), V::Str(p))]);
        x.end("uses-permission");
    }
    x.start(
        "application",
        &[
            (names("label"), V::Str("Example Tool")),
            (names("icon"), V::Ref(0x7f01_0000)),
        ],
    );
    x.end("application");
    x.end("manifest");
    x.finish()
}

// --- ZIP and signing block --------------------------------------------

const CERT: &[u8] = b"0\x82\x01\x0afake DER certificate for the tests";

fn prefixed(b: &[u8]) -> Vec<u8> {
    let mut out = (b.len() as u32).to_le_bytes().to_vec();
    out.extend(b);
    out
}

/// A v2 signature scheme block holding `CERT`.
fn signing_block() -> Vec<u8> {
    let certificates = prefixed(&prefixed(CERT));
    let digests = prefixed(&prefixed(b"digest"));
    let signed_data = [digests, certificates, prefixed(b"")].concat();
    let signer = [
        prefixed(&signed_data),
        prefixed(b"signatures"),
        prefixed(b"pubkey"),
    ]
    .concat();
    let signers = prefixed(&prefixed(&signer));
    let mut value = 0x7109_871au32.to_le_bytes().to_vec();
    value.extend(signers);
    let mut pair = (value.len() as u64).to_le_bytes().to_vec();
    pair.extend(value);
    // A padding pair, as apksigner adds.
    let mut padding = 12u64.to_le_bytes().to_vec();
    padding.extend(0x4272_6577u32.to_le_bytes());
    padding.extend([0u8; 8]);
    let pairs = [pair, padding].concat();
    let size = (pairs.len() + 24) as u64;
    [
        size.to_le_bytes().to_vec(),
        pairs,
        size.to_le_bytes().to_vec(),
        b"APK Sig Block 42".to_vec(),
    ]
    .concat()
}

fn zip(files: &[(&str, &[u8], bool)], signed: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data, deflate) in files {
        let stored = if *deflate {
            let mut e =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data).unwrap();
            e.finish().unwrap()
        } else {
            data.to_vec()
        };
        let method: u16 = if *deflate { 8 } else { 0 };
        let offset = out.len() as u32;
        let header = |sig: u32, central: bool| {
            let mut h = sig.to_le_bytes().to_vec();
            if central {
                h.extend(20u16.to_le_bytes());
            }
            h.extend(20u16.to_le_bytes());
            h.extend(0u16.to_le_bytes());
            h.extend(method.to_le_bytes());
            h.extend([0u8; 4]); // time, date
            h.extend(0u32.to_le_bytes()); // crc (not checked)
            h.extend((stored.len() as u32).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            if central {
                h.extend([0u8; 6]); // comment, disk, internal attrs
                // external attrs, then the local header offset
                h.extend(0u32.to_le_bytes());
                h.extend(offset.to_le_bytes());
            }
            h.extend(name.as_bytes());
            h
        };
        out.extend(header(0x0403_4b50, false));
        out.extend(&stored);
        central.extend(header(0x0201_4b50, true));
    }
    if signed {
        out.extend(signing_block());
    }
    let cd_offset = out.len() as u32;
    out.extend(&central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

fn apk(obfuscated: bool, signed: bool) -> Vec<u8> {
    let payload = vec![7u8; 300_000];
    let manifest = manifest(obfuscated);
    zip(
        &[
            ("AndroidManifest.xml", &manifest, true),
            ("classes.dex", &payload, false),
            ("lib/arm64-v8a/libtool.so", b"elf", true),
            ("lib/armeabi-v7a/libtool.so", b"elf", true),
            ("resources.arsc", &resource_table(), false),
            ("res/mipmap-hdpi-v4/ic_launcher.png", b"\x89PNG hdpi", false),
            (
                "res/mipmap-xxxhdpi-v4/ic_launcher.png",
                b"\x89PNG xxxhdpi",
                true,
            ),
            (
                "res/mipmap-anydpi-v26/ic_launcher.xml",
                b"<adaptive/>",
                true,
            ),
        ],
        signed,
    )
}

#[tokio::test]
async fn manifest_signer_and_native_code_are_read() {
    let file = apk(false, true);
    let m = read_manifest(file.as_slice(), file.len() as u64)
        .await
        .unwrap();
    assert_eq!(m.package_name, "org.example.tool");
    assert_eq!(
        (m.version_code, m.version_name.as_deref()),
        (42, Some("1.4.2"))
    );
    assert_eq!(
        (m.min_sdk, m.target_sdk, m.max_sdk),
        (Some(24), Some(35), None)
    );
    assert_eq!(m.label.as_deref(), Some("Example Tool"));
    assert_eq!(m.icon_resource, Some(0x7f01_0000));
    // The icon served beside the APK, hashed for the F-Droid index.
    let icon_sha256: String = Sha256::digest(b"\x89PNG xxxhdpi")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(m.icon_sha256, Some(icon_sha256));
    assert_eq!(m.icon_size, Some(12));
    assert_eq!(
        m.permissions,
        ["android.permission.CAMERA", "android.permission.INTERNET"]
    );
    assert_eq!(m.native_code, ["arm64-v8a", "armeabi-v7a"]);
    assert_eq!(m.arch(), "arm64-v8a,armeabi-v7a");
    let expected: String = Sha256::digest(CERT)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(m.signer_sha256.as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn obfuscated_attribute_names_fall_back_to_resource_ids() {
    let file = apk(true, true);
    let m = read_manifest(file.as_slice(), file.len() as u64)
        .await
        .unwrap();
    assert_eq!(m.version_code, 42);
    assert_eq!(m.min_sdk, Some(24));
    assert_eq!(m.label.as_deref(), Some("Example Tool"));
}

#[tokio::test]
async fn v1_only_apks_have_no_signer_and_requests_stay_few() {
    let file = apk(false, false);
    let (meta, requests) = shelf_formats::parse_package(
        PackageFormat::Apk,
        Box::new(file.clone()),
        file.len() as u64,
    )
    .await;
    let meta = meta.unwrap();
    assert_eq!(meta.summary.name, "org.example.tool");
    assert_eq!(meta.summary.version, "1.4.2");
    assert_eq!(meta.summary.arch, "arm64-v8a,armeabi-v7a");
    let data: serde_json::Value = serde_json::from_str(&meta.data).unwrap();
    assert!(data["signerSha256"].is_null());
    assert_eq!(data["iconSize"], 12);
    // Tail (with the central directory), signing block footer, then the
    // header and data of the manifest, the resource table and the icon:
    // never the 300 kB payload.
    assert!(requests <= 8, "{requests} requests");
}

#[tokio::test]
async fn the_highest_density_bitmap_icon_is_extracted() {
    use shelf_formats::apk::read_icon;
    let file = apk(false, true);
    let size = file.len() as u64;
    let icon = read_icon(file.as_slice(), size, 0x7f01_0000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(icon.path, "res/mipmap-xxxhdpi-v4/ic_launcher.png");
    assert_eq!(icon.bytes, b"\x89PNG xxxhdpi");
    assert_eq!(icon.content_type(), "image/png");
    // Through a reference.
    let via = read_icon(file.as_slice(), size, 0x7f02_0000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(via.path, icon.path);
    // Unknown resource: no icon, not an error.
    assert!(
        read_icon(file.as_slice(), size, 0x7f05_0000)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn broken_files_are_rejected() {
    let not_zip = vec![0u8; 1000];
    assert!(read_manifest(not_zip.as_slice(), 1000).await.is_err());
    let no_manifest = zip(&[("classes.dex", b"x", false)], false);
    let err = read_manifest(no_manifest.as_slice(), no_manifest.len() as u64)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("AndroidManifest.xml"), "{err}");
    // Truncated: the end record points past the data.
    let file = apk(false, true);
    let cut = &file[100_000..];
    assert!(read_manifest(cut, cut.len() as u64).await.is_err());
}

/// The F-Droid client, read over HTTP ranges. Expected values are public:
/// its application id and the fingerprint of the F-Droid signing key.
#[tokio::test]
#[ignore = "network: run with --ignored"]
async fn live_fdroid_client() {
    use shelf_forge::Forge;
    let url = "https://f-droid.org/F-Droid.apk";
    // The total size, from the Content-Range of a one-byte read.
    let probe = reqwest::Client::new()
        .get(url)
        .header("Range", "bytes=0-0")
        .header("Accept-Encoding", "identity")
        .send()
        .await
        .unwrap();
    let range = probe.headers()["content-range"]
        .to_str()
        .unwrap()
        .to_owned();
    let size: u64 = range.rsplit('/').next().unwrap().parse().unwrap();
    let forge = shelf_forge::GitHub::new("https://api.github.com", None).unwrap();
    let reader = forge.range_reader(
        &shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
        url,
    );
    let m = read_manifest(&*reader, size).await.unwrap();
    assert_eq!(m.package_name, "org.fdroid.fdroid");
    assert_eq!(
        m.signer_sha256.as_deref(),
        Some("43238d512c1e5eb2d6569f4a3afbf5523418b82e0a3ed1552770abb9a9c9ccab")
    );
    assert!(m.version_code > 1_000_000, "{}", m.version_code);
    assert!(m.min_sdk.is_some_and(|v| v >= 21));
    assert!(
        m.permissions
            .iter()
            .any(|p| p == "android.permission.INTERNET")
    );
    println!("{m:#?}");
}
