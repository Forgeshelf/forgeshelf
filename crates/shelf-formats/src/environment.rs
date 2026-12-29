//! Environments (`prod`, `staging`…): a published state pinned under a
//! name of its own. Promoting copies the metadata of a channel (or of the
//! environment itself, for a rollback) under the environment's name, with
//! a fresh date and new signatures: clients refuse metadata older than
//! what they already have (F-Droid always, apt and dnf when it looks like
//! a replay). Package files are content-addressed and stay as they are.

use chrono::{DateTime, Utc};
use serde_json::Value;
use shelf_signing::jar::JarSigner;
use shelf_signing::{Signer, SigningError};

use crate::File;
use crate::apt::release_date;
use crate::output::sha256_hex;

/// APT: `dists/<from>/…` becomes `dists/<to>/…`; `Release` names the new
/// suite, date and `Valid-Until` (none without `valid_until`) and is
/// signed again (`Release.gpg`, `InRelease`).
pub fn retarget_apt(
    files: &[(String, Vec<u8>)],
    from: &str,
    to: &str,
    date: DateTime<Utc>,
    valid_until: Option<DateTime<Utc>>,
    signer: &Signer,
) -> Result<Vec<File>, SigningError> {
    let from_prefix = format!("dists/{from}/");
    let to_prefix = format!("dists/{to}/");
    let mut out = Vec::new();
    let mut release = None;
    for (path, bytes) in files {
        let Some(rest) = path.strip_prefix(&from_prefix) else {
            continue;
        };
        match rest {
            "Release" => release = Some(String::from_utf8_lossy(bytes).into_owned()),
            "Release.gpg" | "InRelease" => {}
            _ => out.push(File {
                path: format!("{to_prefix}{rest}"),
                bytes: bytes.clone(),
            }),
        }
    }
    let release = release.ok_or_else(|| SigningError::Sign("no Release file to promote".into()))?;
    let release: String = release
        .lines()
        .filter(|line| !line.starts_with("Valid-Until: "))
        .flat_map(|line| {
            if line.starts_with("Suite: ") {
                vec![format!("Suite: {to}")]
            } else if line.starts_with("Codename: ") {
                vec![format!("Codename: {to}")]
            } else if line.starts_with("Date: ") {
                let mut lines = vec![format!("Date: {}", release_date(date))];
                lines.extend(valid_until.map(|v| format!("Valid-Until: {}", release_date(v))));
                lines
            } else {
                vec![line.to_owned()]
            }
        })
        .map(|line| line + "\n")
        .collect();
    out.push(File {
        path: format!("{to_prefix}Release"),
        bytes: release.clone().into_bytes(),
    });
    out.push(File {
        path: format!("{to_prefix}Release.gpg"),
        bytes: signer.sign_detached(release.as_bytes())?.into_bytes(),
    });
    out.push(File {
        path: format!("{to_prefix}InRelease"),
        bytes: signer.clearsign(&release)?.into_bytes(),
    });
    Ok(out)
}

/// RPM: same `repodata/`, a new revision in `repomd.xml`, signed again.
pub fn retarget_rpm(
    files: &[(String, Vec<u8>)],
    revision: DateTime<Utc>,
    signer: &Signer,
) -> Result<Vec<File>, SigningError> {
    let mut out = Vec::new();
    let mut repomd = None;
    for (path, bytes) in files {
        match path.as_str() {
            "repodata/repomd.xml" => repomd = Some(String::from_utf8_lossy(bytes).into_owned()),
            "repodata/repomd.xml.asc" => {}
            p if p.starts_with("repodata/") => out.push(File {
                path: path.clone(),
                bytes: bytes.clone(),
            }),
            _ => {}
        }
    }
    let repomd = repomd.ok_or_else(|| SigningError::Sign("no repomd.xml to promote".into()))?;
    let repomd = match (repomd.find("<revision>"), repomd.find("</revision>")) {
        (Some(start), Some(end)) if start < end => format!(
            "{}<revision>{}{}",
            &repomd[..start],
            revision.timestamp(),
            &repomd[end..]
        ),
        _ => return Err(SigningError::Sign("repomd.xml without a revision".into())),
    };
    out.push(File {
        path: "repodata/repomd.xml.asc".into(),
        bytes: signer.sign_detached(repomd.as_bytes())?.into_bytes(),
    });
    out.push(File {
        path: "repodata/repomd.xml".into(),
        bytes: repomd.into_bytes(),
    });
    Ok(out)
}

/// F-Droid: the indexes announce the environment's address and a new
/// timestamp; `entry.json` points at the new `index-v2.json`; the JARs
/// are signed again.
pub fn retarget_fdroid(
    files: &[(String, Vec<u8>)],
    address: &str,
    timestamp: DateTime<Utc>,
    jar: Option<&JarSigner>,
) -> Result<Vec<File>, SigningError> {
    let get = |name: &str| -> Result<Value, SigningError> {
        let bytes = files
            .iter()
            .find(|(p, _)| p == name)
            .map(|(_, b)| b)
            .ok_or_else(|| SigningError::Sign(format!("no {name} to promote")))?;
        serde_json::from_slice(bytes).map_err(|e| SigningError::Sign(format!("{name}: {e}")))
    };
    let millis = timestamp.timestamp_millis();
    let mut v2 = get("index-v2.json")?;
    v2["repo"]["timestamp"] = millis.into();
    v2["repo"]["address"] = address.into();
    let v2 = serde_json::to_vec(&v2).expect("JSON in memory");
    let v2_sha = sha256_hex(&v2);
    let mut entry = get("entry.json")?;
    entry["timestamp"] = millis.into();
    entry["index"]["name"] = format!("/{}", crate::fdroid::index_v2_path(&v2_sha)).into();
    entry["index"]["sha256"] = v2_sha.clone().into();
    entry["index"]["size"] = v2.len().into();
    let entry = serde_json::to_vec(&entry).expect("JSON in memory");
    let mut v1 = get("index-v1.json")?;
    v1["repo"]["timestamp"] = millis.into();
    v1["repo"]["address"] = address.into();
    let v1 = serde_json::to_vec(&v1).expect("JSON in memory");

    let mut out = vec![
        File {
            path: crate::fdroid::index_v2_path(&v2_sha),
            bytes: v2.clone(),
        },
        File {
            path: "index-v2.json".into(),
            bytes: v2,
        },
        File {
            path: "index-v1.json".into(),
            bytes: v1.clone(),
        },
    ];
    if let Some(jar) = jar {
        out.push(File {
            path: "index-v1.jar".into(),
            bytes: jar.sign_jar(&[("index-v1.json", &v1)])?,
        });
        out.push(File {
            path: "entry.jar".into(),
            bytes: jar.sign_jar(&[("entry.json", &entry)])?,
        });
    }
    // Written last, like a publication: it points at everything else.
    out.push(File {
        path: "entry.json".into(),
        bytes: entry,
    });
    Ok(out)
}
