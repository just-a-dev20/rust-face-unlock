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
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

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

fn provision(path: &Path, bytes: &[u8], digest: &str) -> Result<()> {
    ensure!(
        bytes.len() < 16384 && format!("{:x}", Sha256::digest(bytes)) == digest,
        "Profil geändert"
    );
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
            std::io::stdin().take(16384).read_to_end(&mut bytes)?;
            let config = if pam_service::native()? {
                provision(&approval.with_extension("json"), &bytes, digest)?;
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
    #[test]
    fn pam_creation_never_replaces_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("kde-face");
        publish(&path, b"existing", false)?;
        assert!(publish(&path, b"replacement", false).is_err());
        assert_eq!(fs::read(&path)?, b"existing");
        Ok(())
    }
}
