//! Writes a public key and signatures for an external check with `gpgv`
//! (what apt and dnf rely on). Run with
//! `FORGESHELF_SIGNING_OUT=/some/dir cargo test -p shelf-signing --test interop -- --ignored`.

use shelf_signing::Signer;

#[test]
#[ignore = "writes files for an external gpgv check"]
fn write_signatures_for_gpgv() {
    let out = std::env::var("FORGESHELF_SIGNING_OUT").expect("FORGESHELF_SIGNING_OUT");
    let s = Signer::generate("Forgeshelf interop <interop@example.test>").unwrap();
    let release = "Origin: Forgeshelf\nLabel: Forgeshelf\nSuite: stable\nCodename: stable\n\
Date: Wed, 09 Dec 2026 00:00:00 UTC\nArchitectures: amd64\nComponents: main\n\
SHA256:\n 0000000000000000000000000000000000000000000000000000000000000000 0 main/binary-amd64/Packages\n";
    std::fs::write(format!("{out}/public.asc"), s.public_key_armored()).unwrap();
    std::fs::write(format!("{out}/Release"), release).unwrap();
    std::fs::write(format!("{out}/InRelease"), s.clearsign(release).unwrap()).unwrap();
    std::fs::write(
        format!("{out}/Release.gpg"),
        s.sign_detached(release.as_bytes()).unwrap(),
    )
    .unwrap();
}
