use anyhow::{Result, ensure};
use std::{fs, path::Path};

pub const PATH: &str = "/etc/pam.d/kde-face";
pub const CONFIG: &[u8] = include_bytes!("../packaging/kde-face");

pub const NATIVE: &[u8] = include_bytes!("../packaging/kde-face-native");

pub fn native() -> Result<bool> {
    if installed()? {
        return Ok(fs::read(PATH)? == NATIVE);
    }
    Ok(
        Path::new("/usr/local/lib/security/pam_rust_face_unlock.so").is_file()
            && Path::new("/run/rust-face-unlock.sock").exists(),
    )
}

pub fn installed() -> Result<bool> {
    check(Path::new(PATH), Path::new("/usr/lib/pam.d/kde-face"))
}

// Never take over another face provider or shadow a distribution's configuration.
fn check(local: &Path, vendor: &Path) -> Result<bool> {
    let conflict = "Der PAM-Dienst kde-face ist bereits anderweitig eingerichtet.";
    match fs::symlink_metadata(local) {
        Ok(meta) => {
            ensure!(meta.is_file(), conflict);
            let config = fs::read(local)?;
            ensure!(config == CONFIG || config == NATIVE, conflict);
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            ensure!(!vendor.try_exists()? && !vendor.is_symlink(), conflict);
            Ok(false)
        }
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_competing_pam_configurations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let local = dir.path().join("local");
        let vendor = dir.path().join("vendor");
        assert!(!check(&local, &vendor)?);
        fs::write(&vendor, b"other")?;
        assert!(check(&local, &vendor).is_err());
        fs::write(&local, b"other")?;
        assert!(check(&local, &vendor).is_err());
        fs::write(&local, CONFIG)?;
        assert!(check(&local, &vendor)?);
        fs::write(&local, NATIVE)?;
        assert!(check(&local, &vendor)?);
        Ok(())
    }
}
