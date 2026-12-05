//! What the repository generators produce, and helpers they share.

use std::io::Write;

use sha2::{Digest, Sha256};

/// A generated file, path from the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: String,
    pub bytes: Vec<u8>,
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Reproducible gzip: no file name, no timestamp. The same content always
/// gives the same bytes, hence the same content-addressed path.
pub(crate) fn gzip(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), flate2::Compression::best());
    enc.write_all(data).expect("writing to memory");
    enc.finish().expect("writing to memory")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_is_reproducible() {
        assert_eq!(gzip(b"Package: x\n"), gzip(b"Package: x\n"));
    }
}
