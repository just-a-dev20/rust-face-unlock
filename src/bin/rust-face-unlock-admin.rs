//! Invoked only by pkexec. No camera access or user-controlled file paths.
#![forbid(unsafe_code)]

#[path = "../pam_service.rs"]
mod pam_service;

use std::{
    env, fs,
    io::{ErrorKind, Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use nix::unistd::{Group, Uid};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

const MAX_PROFILE_BYTES: usize = 16384;
const EMBEDDING_DIM: usize = 128;

fn publish(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().context("Fehlendes Verzeichnis")?)?;
    file.write_all(data)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

fn validate_embedding(value: &Value) -> Result<()> {
    let items = value.as_array().context("Ungültiges Gesichtsprofil")?;
    ensure!(items.len() == EMBEDDING_DIM, "Ungültiges Gesichtsprofil");
    let mut norm = 0.0f32;
    for item in items {
        let x = item.as_f64().context("Ungültiges Gesichtsprofil")? as f32;
        ensure!(x.is_finite(), "Ungültiges Gesichtsprofil");
        norm += x * x;
    }
    ensure!((0.999..=1.001).contains(&norm), "Ungültiges Gesichtsprofil");
    Ok(())
}

fn validate_profile_bytes(bytes: &[u8], digest: &str) -> Result<()> {
    ensure!(
        !bytes.is_empty()
            && bytes.len() < MAX_PROFILE_BYTES
            && format!("{:x}", Sha256::digest(bytes)) == digest,
        "Profil geändert"
    );
    let value: Value = serde_json::from_slice(bytes).context("Ungültiges Gesichtsprofil")?;
    let root = value.as_object().context("Ungültiges Gesichtsprofil")?;
    ensure!(
        root.len() == 2 && root.contains_key("devices") && root.contains_key("face"),
        "Ungültiges Gesichtsprofil"
    );
    let devices = root["devices"]
        .as_object()
        .context("Ungültiges Gesichtsprofil")?;
    let rgb_index = devices
        .get("rgb")
        .and_then(|d| d.get("index"))
        .and_then(Value::as_u64)
        .context("Ungültiges Gesichtsprofil")?;
    let ir_index = devices
        .get("ir")
        .and_then(|d| d.get("index"))
        .and_then(Value::as_u64)
        .context("Ungültiges Gesichtsprofil")?;
    ensure!(rgb_index != ir_index, "Doppelte Kamera im Profil");
    let face = root["face"]
        .as_object()
        .context("Ungültiges Gesichtsprofil")?;
    validate_embedding(face.get("rgb").context("Ungültiges Gesichtsprofil")?)?;
    validate_embedding(face.get("ir").context("Ungültiges Gesichtsprofil")?)?;
    if let Some(alignment) = face.get("alignment") {
        let obj = alignment.as_object().context("Ungültiges Gesichtsprofil")?;
        let delta = obj
            .get("center_delta")
            .and_then(Value::as_array)
            .context("Ungültiges Gesichtsprofil")?;
        ensure!(
            delta.len() == 2
                && delta
                    .iter()
                    .all(|v| v.as_f64().is_some_and(|x| x.is_finite() && x.abs() <= 1.0)),
            "Ungültiges Gesichtsprofil"
        );
        let ratio = obj
            .get("scale_ratio")
            .and_then(Value::as_f64)
            .context("Ungültiges Gesichtsprofil")?;
        ensure!(
            ratio.is_finite() && (0.2..=5.0).contains(&ratio),
            "Ungültiges Gesichtsprofil"
        );
    }
    Ok(())
}

fn provision(path: &Path, bytes: &[u8]) -> Result<()> {
    let group = Group::from_name("rust-face-unlock")?.context("Dienstgruppe fehlt")?;
    let mut file = NamedTempFile::new_in(path.parent().context("Fehlendes Verzeichnis")?)?;
    file.write_all(bytes)?;
    std::os::unix::fs::fchown(file.as_file(), None, Some(group.gid.as_raw()))?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o640))?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn main() -> Result<()> {
    ensure!(
        Uid::current().is_root() && Uid::effective().is_root(),
        "Polkit erforderlich"
    );
    let uid: u32 = env::var("PKEXEC_UID")?.parse()?;
    ensure!(uid != 0 && uid != u32::MAX, "Ungültige Benutzer-ID");
    let approval = Path::new("/etc/rust-face-unlock").join(format!("{uid}.sha256"));
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [op, digest] if op == "approve" => {
            ensure!(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "Ungültige Prüfsumme"
            );
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(MAX_PROFILE_BYTES as u64)
                .read_to_end(&mut bytes)?;
            // Validate size, digest and JSON structure in both native and pam_exec modes.
            validate_profile_bytes(&bytes, digest)?;
            let config = if pam_service::native()? {
                provision(&approval.with_extension("json"), &bytes)?;
                pam_service::NATIVE
            } else {
                pam_service::CONFIG
            };
            if !pam_service::installed()? {
                publish(Path::new(pam_service::PATH), config, false)?;
            }
            publish(&approval, digest.as_bytes(), true)
        }
        [op] if op == "revoke" => {
            for ext in ["sha256", "login", "sudo", "json"] {
                if let Err(e) = fs::remove_file(approval.with_extension(ext))
                    && e.kind() != ErrorKind::NotFound
                {
                    return Err(e.into());
                }
            }
            Ok(())
        }
        _ => bail!("Unbekannte Aktion"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pam_creation_never_replaces_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("kde-face");
        publish(&path, b"existing", false)?;
        assert!(publish(&path, b"replacement", false).is_err());
        assert_eq!(fs::read(&path)?, b"existing");
        Ok(())
    }

    #[test]
    fn validates_profile_bytes_and_digest() {
        let mut v = vec![0.0; EMBEDDING_DIM];
        v[0] = 1.0;
        let device = |index| json!({"index": index, "card": "cam", "driver": "test", "bus": "usb"});
        let bytes = serde_json::to_vec(&json!({
            "devices": {"rgb": device(0), "ir": device(2)},
            "face": {"rgb": v, "ir": v}
        }))
        .unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        assert!(validate_profile_bytes(&bytes, &digest).is_ok());
        assert!(validate_profile_bytes(&bytes, &"0".repeat(64)).is_err());
        assert!(validate_profile_bytes(b"{}", &format!("{:x}", Sha256::digest(b"{}"))).is_err());
    }
}
