//! State and tested digest are JSON. Preview frames use an @frame prefix,
//! and instructions are flushed as individual text lines.
use std::{
    io::Write,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::json;

use crate::{
    camera, enroll, pam_service,
    profile::{Store, approval_path, has_system_profile},
    verify_profile,
};

fn provisioned() -> Result<bool> {
    Ok(!pam_service::native()? || approval_path().with_extension("json").try_exists()?)
}

fn state(store: &Store) -> Result<()> {
    let path = store.path();
    let present = path.is_symlink() || path.try_exists()?;
    let mut extra_scopes = Vec::new();
    for scope in ["login", "sudo"] {
        if approval_path().with_extension(scope).try_exists()? {
            extra_scopes.push(scope);
        }
    }
    let mut state = json!({
        "cameras": camera::choices(),
        "present": present,
        "orphan": !present && has_system_profile()?,
        "approved": false,
        "installed": false,
        "extraScopes": extra_scopes
    });
    match pam_service::installed() {
        Ok(installed) => state["installed"] = installed.into(),
        Err(err) => state["conflict"] = err.to_string().into(),
    }
    if present {
        match store.load() {
            Ok(checked) => {
                state["approved"] =
                    (checked.check_approval().is_ok() && provisioned().unwrap_or(false)).into();
                state["devices"] = json!(checked.profile.devices);
                state["fingerprint"] = checked.digest[..8].into();
            }
            Err(err) => state["problem"] = err.to_string().into(),
        }
    }
    println!("{state}");
    Ok(())
}

fn authorize(args: &[&str], profile: &[u8]) -> Result<()> {
    let mut child = Command::new("/usr/bin/pkexec")
        .args([
            "--disable-internal-agent",
            "/usr/local/libexec/rust-face-unlock-admin",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .context("Polkit konnte nicht gestartet werden")?;
    // Never put biometric data in argv, the environment or a temporary path.
    let sent = child
        .stdin
        .take()
        .context("Keine Eingabe")?
        .write_all(profile);
    let status = child.wait()?;
    match status.code() {
        Some(0) => Ok(sent?),
        Some(126) => bail!("Autorisierung abgebrochen."),
        _ => bail!("Administrative Freigabe fehlgeschlagen."),
    }
}

pub fn run(store: &Store, args: &[String]) -> Result<()> {
    match args {
        [op] if op == "state" => state(store),
        [op, rgb, ir] if op == "enroll" => enroll(store, rgb.parse()?, ir.parse()?, true),
        [op] if op == "verify" => {
            let checked = store.load()?;
            verify_profile(&checked.profile, true)?;
            println!("{}", json!({"tested": checked.digest}));
            Ok(())
        }
        [op, tested] if op == "activate" => {
            let checked = store.load()?;
            ensure!(
                *tested == checked.digest,
                "Das Profil hat sich geändert. Bitte erneut testen."
            );
            if !pam_service::installed()? || checked.check_approval().is_err() || !provisioned()? {
                authorize(&["approve", tested], &checked.bytes)?;
            }
            let current = store.load()?;
            ensure!(
                current.digest == *tested && pam_service::installed()? && provisioned()?,
                "Profil oder PAM-Dienst geändert."
            );
            current.check_approval()
        }
        [op] if op == "remove" => {
            if has_system_profile()? {
                authorize(&["revoke"], &[])?;
            }
            if store.path().is_symlink() || store.path().try_exists()? {
                store.remove()?;
            }
            Ok(())
        }
        _ => bail!("Unbekannte Einrichtungsaktion"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn refuses_changed_profile_before_calling_polkit() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = Store::new(home.path());
        store.prepare()?;
        let mut v = vec![0.0; 128];
        v[0] = 1.0;
        let device = |index| json!({"index":index, "card":"camera", "driver":"test", "bus":"usb"});
        store.save(&serde_json::from_value(json!({
            "devices": {"rgb":device(2), "ir":device(4)},
            "face": {"rgb":v, "ir":v}
        }))?)?;
        let tested = store.load()?.digest;
        let mut bytes = fs::read(store.path())?;
        bytes.push(b' ');
        fs::write(store.path(), bytes)?;
        let error = run(&store, &["activate".into(), tested]).unwrap_err();
        assert!(error.to_string().contains("geändert"));
        Ok(())
    }
}
