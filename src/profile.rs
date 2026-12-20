use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use nix::{libc, unistd::Uid};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::{camera::Devices, recognition::Template};

pub const APPROVALS: &str = "/etc/rust-face-unlock";

pub struct CheckedProfile {
    pub profile: Profile,
    pub digest: String,
    pub bytes: Vec<u8>,
}

pub fn approval_path() -> PathBuf {
    Path::new(APPROVALS).join(format!("{}.sha256", Uid::current()))
}

pub fn has_system_profile() -> Result<bool> {
    Ok(approval_path().try_exists()? || approval_path().with_extension("json").try_exists()?)
}

impl CheckedProfile {
    pub fn check_approval(&self) -> Result<()> {
        let path = approval_path();
        for entry in [Path::new(APPROVALS), path.as_path()] {
            let meta = fs::symlink_metadata(entry).context("Keine Freigabe für PAM")?;
            ensure!(
                meta.uid() == 0 && meta.mode() & 0o022 == 0 && !meta.is_symlink(),
                "Unsichere Freigabe"
            );
        }
        let expected = fs::read_to_string(path)?;
        self.verify_digest(&expected)
    }

    fn verify_digest(&self, expected: &str) -> Result<()> {
        ensure!(
            expected.trim() == self.digest,
            "Geändertes Profil benötigt eine neue Freigabe"
        );
        Ok(())
    }

    pub fn approval_command(&self) -> String {
        format!(
            "echo {} | sudo -k /usr/bin/tee {} >/dev/null",
            self.digest,
            approval_path().display()
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub devices: Devices,
    pub face: Template,
}

pub struct Store(PathBuf);

impl Store {
    pub fn new(home: &Path) -> Self {
        Self(home.join(".rust-face-unlock"))
    }

    pub fn path(&self) -> PathBuf {
        self.0.join("profile-v1.json")
    }

    fn check_directory(&self) -> Result<()> {
        let meta = fs::symlink_metadata(&self.0).context("Kein Profilverzeichnis")?;
        ensure!(
            meta.is_dir() && meta.uid() == Uid::current().as_raw() && meta.mode() & 0o077 == 0,
            "Unsicheres Profilverzeichnis (0700 erforderlich)"
        );
        Ok(())
    }

    pub fn prepare(&self) -> Result<()> {
        if let Err(e) = DirBuilder::new().mode(0o700).create(&self.0)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        self.check_directory()?;
        ensure!(
            !self.path().try_exists()?,
            "Profil existiert bereits. Zuerst mit remove löschen."
        );
        Ok(())
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        self.check_directory()?;
        profile.face.validate()?;
        let temp = NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(temp.as_file(), profile)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(self.path())?;
        File::open(&self.0)?.sync_all()?;
        Ok(())
    }

    pub fn load(&self) -> Result<CheckedProfile> {
        self.check_directory()?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.path())
            .context("Kein lesbares Profil")?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == Uid::current().as_raw()
                && meta.mode() & 0o077 == 0
                && meta.nlink() == 1
                && meta.len() < 16384,
            "Unsichere oder beschädigte Profildatei"
        );
        // Authenticate the exact bytes that we parse, without reopening the path.
        let mut bytes = Vec::new();
        file.take(16384).read_to_end(&mut bytes)?;
        ensure!(bytes.len() < 16384, "Profil zu groß");
        Self::parse(bytes)
    }

    pub fn parse(bytes: Vec<u8>) -> Result<CheckedProfile> {
        let digest = format!("{:x}", Sha256::digest(&bytes));
        let profile: Profile = serde_json::from_slice(&bytes)?;
        profile.face.validate()?;
        ensure!(
            profile.devices.rgb.index != profile.devices.ir.index,
            "Doppelte Kamera im Profil"
        );
        Ok(CheckedProfile {
            profile,
            digest,
            bytes,
        })
    }

    pub fn remove(&self) -> Result<()> {
        self.check_directory()?;
        fs::remove_file(self.path())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn fixture() -> Profile {
        let mut v = vec![0.0; 128];
        v[0] = 1.0;
        let device = |index| json!({"index":index, "card":"camera", "driver":"test", "bus":"usb"});
        serde_json::from_value(json!({
            "devices": {"rgb":device(0), "ir":device(2)},
            "face": {"rgb":v, "ir":v}
        }))
        .unwrap()
    }

    #[test]
    fn private_atomic_profile_lifecycle() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = Store::new(home.path());
        store.prepare()?;
        store.save(&fixture())?;
        let original = store.load()?;
        assert_eq!(original.profile.devices.ir.index, 2);
        original.verify_digest(&format!("{}\n", original.digest))?;
        assert!(original.verify_digest("").is_err());
        let mut changed = original.profile;
        changed.devices.ir.index = 4;
        fs::write(store.path(), serde_json::to_vec(&changed)?)?;
        assert!(store.load()?.verify_digest(&original.digest).is_err());
        assert_eq!(fs::metadata(store.path())?.mode() & 0o777, 0o600);
        assert!(store.prepare().is_err());
        assert!(store.save(&fixture()).is_err());
        store.remove()?;
        assert!(store.load().is_err());
        Ok(())
    }

    #[test]
    fn rejects_insecure_links_modes_and_corruption() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = Store::new(home.path());
        store.prepare()?;
        store.save(&fixture())?;
        let path = store.path();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(store.load().is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let other = home.path().join("other");
        fs::rename(&path, &other)?;
        symlink(&other, &path)?;
        assert!(store.load().is_err());
        store.remove()?;
        fs::rename(other, &path)?;
        fs::write(&path, b"{}")?;
        assert!(store.load().is_err());
        fs::set_permissions(&store.0, fs::Permissions::from_mode(0o755))?;
        assert!(store.check_directory().is_err());
        Ok(())
    }
}
