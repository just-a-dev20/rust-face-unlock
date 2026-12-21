#![forbid(unsafe_code)]

mod camera;
mod daemon;
mod pam_service;
mod preview;
mod profile;
mod recognition;
mod setup;

use std::{
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use facecore::FaceEngine;
use nix::{
    sys::prctl,
    unistd::{Uid, User},
};

use camera::Cameras;
use profile::{Profile, Store};
use recognition::{Challenge, Enrollment, Stage, Template};

const MODELS: &str = "/usr/local/share/rust-face-unlock";
const HELP: &str = "rust-face-unlock – Gesichtserkennung mit RGB und Infrarot

  cameras          Verfügbare Kameras und mögliche Rollen anzeigen
  enroll RGB IR    Eigenes Gesicht aufnehmen (z. B. enroll 0 2)
  verify           Entsperrung mit beiden Kameras testen
  status           Gespeicherte Kameraauswahl anzeigen
  remove           Eigenes Profil löschen";

fn prompt(message: &str) -> Result<()> {
    println!("{message}");
    io::stdout().flush()?;
    Ok(())
}

fn verify(
    engine: &FaceEngine,
    cameras: &mut Cameras,
    face: &Template,
    mut report: impl FnMut(&str) -> Result<()>,
    mut frame: impl FnMut(&facecore::BgrImage) -> Result<()>,
) -> Result<()> {
    let entropy = getrandom::u32().map_err(|_| anyhow::anyhow!("Keine Zufallsquelle"))?;
    let start = Instant::now();
    let mut challenge = Challenge::from_entropy(entropy, start);
    let mut stage = Stage::Center;
    report(challenge.prompt())?;
    let deadline = start + Duration::from_secs(12);
    loop {
        let images = cameras.capture(engine)?;
        frame(&images.0)?;
        let observation = recognition::observe(engine, images)?;
        let now = Instant::now();
        ensure!(
            now < deadline,
            "Zeit abgelaufen. Beleuchtung und beide Kameras prüfen."
        );
        let next = challenge.advance(face, observation, now)?;
        if next != stage {
            report(challenge.prompt())?;
            stage = next;
        }
        if stage == Stage::Done {
            return Ok(());
        }
    }
}

fn verify_profile(profile: &Profile, preview: bool) -> Result<()> {
    let devices = &profile.devices;
    let mut cameras = Cameras::start(devices.rgb.index, devices.ir.index, Some(devices))?;
    let engine = recognition::load(Path::new(MODELS))?;
    verify(&engine, &mut cameras, &profile.face, prompt, |rgb| {
        if preview {
            preview::frame(rgb, 5)?;
        }
        Ok(())
    })
}

fn enroll(store: &Store, rgb: usize, ir: usize, preview: bool) -> Result<()> {
    ensure!(
        !profile::has_system_profile()?,
        "Vor der Neuaufnahme die bisherige Freigabe in den Systemeinstellungen widerrufen."
    );
    store.prepare()?;
    let mut cameras = Cameras::start(rgb, ir, None)?;
    let engine = recognition::load(Path::new(MODELS))?;
    prompt("Allein und gerade in die Kameras schauen. Fünf Bildpaare werden erfasst.")?;
    let mut enrollment = Enrollment::default();
    let deadline = Instant::now() + Duration::from_secs(20);
    let face = loop {
        ensure!(
            Instant::now() < deadline,
            "Kein stabiles Gesicht in beiden Kameras. IR-Beleuchtung prüfen."
        );
        let images = cameras.capture(&engine)?;
        if preview {
            preview::frame(&images.0, enrollment.count())?;
        }
        if let Some(sample) = recognition::observe(&engine, images)?
            && let Some(face) = enrollment.add(sample)?
        {
            break face;
        }
    };
    prompt("Bitte das neue Profil mit einer Kopfbewegung bestätigen.")?;
    verify(&engine, &mut cameras, &face, prompt, |rgb| {
        if preview {
            preview::frame(rgb, 5)?;
        }
        Ok(())
    })?;
    store.save(&Profile {
        devices: cameras.devices(),
        face,
    })?;
    prompt("Profil gespeichert.")
}

fn check_pam(
    user: &str,
    service: Option<&str>,
    kind: Option<&str>,
    target: Option<&str>,
    remote: bool,
) -> Result<()> {
    ensure!(
        service == Some("kde-face") && kind == Some("auth") && target == Some(user) && !remote,
        "Unzulässiger PAM-Kontext"
    );
    Ok(())
}

fn run(args: &[String], pam: bool) -> Result<()> {
    let uid = Uid::current();
    ensure!(
        !uid.is_root() && uid == Uid::effective(),
        "Bitte als normaler Benutzer ausführen"
    );
    prctl::set_dumpable(false)?;
    // Only the two explicit settings actions can launch pkexec.
    if !matches!(args, [cmd, op, ..] if cmd == "setup" && matches!(op.as_str(), "activate" | "remove"))
    {
        prctl::set_no_new_privs()?;
    }
    if args == ["serve"] {
        return daemon::run();
    }
    let user = User::from_uid(uid)?.context("Unbekannter Benutzer")?;
    if pam {
        check_pam(
            &user.name,
            env::var("PAM_SERVICE").ok().as_deref(),
            env::var("PAM_TYPE").ok().as_deref(),
            env::var("PAM_USER").ok().as_deref(),
            env::var_os("PAM_RHOST").is_some_and(|v| !v.is_empty()),
        )?;
    }
    let store = Store::new(&user.dir);
    match args {
        [cmd, action @ ..] if cmd == "setup" => setup::run(&store, action),
        [cmd] if cmd == "cameras" => camera::list(),
        [cmd, rgb, ir] if cmd == "enroll" => enroll(
            &store,
            rgb.parse().context("RGB-Index")?,
            ir.parse().context("IR-Index")?,
            false,
        ),
        [cmd] if pam || cmd == "verify" => {
            let checked = store.load()?;
            if pam {
                checked.check_approval()?;
            }
            verify_profile(&checked.profile, false)?;
            if !pam && checked.check_approval().is_err() {
                println!(
                    "Zum Freigeben dieses geprüften Profils für KDE ausführen\n{}",
                    checked.approval_command()
                );
            }
            Ok(())
        }
        [cmd] if cmd == "status" => {
            let checked = store.load()?;
            match checked.check_approval() {
                Ok(()) => println!("Profil für PAM freigegeben"),
                Err(err) => println!("{err}"),
            }
            let devices = checked.profile.devices;
            println!(
                "RGB /dev/video{}  {:?}\nIR  /dev/video{}  {:?}",
                devices.rgb.index, devices.rgb.card, devices.ir.index, devices.ir.card
            );
            Ok(())
        }
        [cmd] if cmd == "remove" => {
            if profile::approval_path()
                .with_extension("json")
                .try_exists()?
            {
                bail!("Systemprofil vorhanden. Bitte in den Systemeinstellungen löschen.");
            }
            store.remove()?;
            prompt("Profil gelöscht.")
        }
        _ => bail!("{HELP}"),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--version"] || args == ["-V"] {
        println!("rust-face-unlock {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args.is_empty() || args == ["--help"] || args == ["-h"] {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let pam = args == ["pam"];
    if pam {
        // Bound the entire PAM invocation, including driver calls and model startup.
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(16));
            std::process::exit(1);
        });
    }
    match run(&args, pam) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if pam {
                println!("Gesichtsprüfung fehlgeschlagen. Bitte Passwort verwenden.");
            } else {
                eprintln!("Fehler: {err:#}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pam_is_restricted_to_local_screen_owner() {
        let face = Some("kde-face");
        let auth = Some("auth");
        let owner = Some("owner");
        assert!(check_pam("owner", face, auth, owner, false).is_ok());
        assert!(check_pam("owner", Some("sudo"), auth, owner, false).is_err());
        assert!(check_pam("owner", face, Some("account"), owner, false).is_err());
        assert!(check_pam("other", face, auth, owner, false).is_err());
        assert!(check_pam("owner", face, auth, owner, true).is_err());
        assert!(check_pam("owner", face, auth, None, false).is_err());
    }
}
