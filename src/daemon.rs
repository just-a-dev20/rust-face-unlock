//! Single camera owner. Only the systemd socket accepts requests. Neither
//! camera indices nor biometric data come from the requesting process.
use crate::{
    MODELS,
    camera::Cameras,
    profile::{APPROVALS, CheckedProfile, Store},
    recognition, verify,
};
use anyhow::{Context, Result, ensure};
use facecore::FaceEngine;
use rustix::net::sockopt::socket_peercred;
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::Path,
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Attempts(HashMap<u32, Vec<Instant>>);

impl Attempts {
    fn begin(&mut self, uid: u32, now: Instant) -> Result<()> {
        self.0.retain(|_, times| {
            times.retain(|t| now.duration_since(*t) < WINDOW);
            !times.is_empty()
        });
        let times = self.0.entry(uid).or_default();
        ensure!(times.len() < 3, "Bitte später erneut versuchen");
        times.push(now);
        Ok(())
    }
}

fn target(peer: u32, request: [u8; 5]) -> Result<(u32, &'static str)> {
    let [kind, a, b, c, d] = request;
    let uid = u32::from_be_bytes([a, b, c, d]);
    ensure!(uid != 0 && uid != u32::MAX, "Ungültiges Konto");
    let scope = match kind {
        b'K' if peer == uid => "sha256",
        b'L' if peer == 0 => "login",
        b'S' if peer == 0 => "sudo",
        _ => anyhow::bail!("Anfrage abgelehnt"),
    };
    Ok((uid, scope))
}

fn active_seat(uid: u32) -> Result<()> {
    // Don't give a background account camera access via the system service.
    let property = |object: &str, id: &str, name: &str| -> Result<String> {
        let out = Command::new("/usr/bin/loginctl")
            .args([object, id, "--value", "--property", name])
            .output()?;
        ensure!(out.status.success(), "Keine aktive Sitzung");
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    };
    let session = property("show-seat", "seat0", "ActiveSession")?;
    ensure!(
        !session.is_empty() && property("show-session", &session, "User")? == uid.to_string(),
        "Keine aktive lokale Sitzung"
    );
    Ok(())
}

fn approved(uid: u32, scope: &str) -> Result<CheckedProfile> {
    let dir = Path::new(APPROVALS);
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
        "Unsicheres Verzeichnis"
    );
    let read = |extension: &str| -> Result<Vec<u8>> {
        let path = dir.join(format!("{uid}.{extension}"));
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.is_file()
                && meta.uid() == 0
                && meta.mode() & 0o022 == 0
                && meta.len() < 16384
                && (extension != "json" || meta.mode() & 7 == 0),
            "Unsichere Datei"
        );
        Ok(fs::read(path)?)
    };
    let profile = Store::parse(read("json")?)?;
    for ext in ["sha256", scope] {
        ensure!(
            std::str::from_utf8(&read(ext)?)?.trim() == profile.digest,
            "Keine Freigabe"
        );
    }
    if scope != "login" {
        active_seat(uid)?;
    }
    Ok(profile)
}

fn connected(stream: &UnixStream) -> Result<()> {
    // A disconnected or misbehaving client cancels capture, including while
    // the challenge is waiting for a head movement.
    let mut next = stream;
    ensure!(
        matches!(next.read(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock),
        "Abgebrochen"
    );
    Ok(())
}

fn handle(mut stream: &UnixStream, engine: &FaceEngine, attempts: &mut Attempts) -> Result<()> {
    let peer = socket_peercred(stream)?.uid.as_raw();
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    let mut request = [0; 5];
    stream.read_exact(&mut request)?;
    let (uid, scope) = target(peer, request)?;
    stream.set_nonblocking(true)?;
    connected(stream)?;
    let checked = approved(uid, scope)?;
    attempts.begin(uid, Instant::now())?;
    writeln!(stream, "I Gesicht wird gesucht …")?;
    let devices = &checked.profile.devices;
    let mut cameras = Cameras::start(devices.rgb.index, devices.ir.index, Some(devices))?;
    verify(
        engine,
        &mut cameras,
        &checked.profile.face,
        |msg| Ok(writeln!(&*stream, "I {msg}")?),
        |_| connected(stream),
    )?;
    drop(cameras);
    ensure!(
        approved(uid, scope)?.digest == checked.digest,
        "Freigabe geändert"
    );
    connected(stream)?;
    writeln!(stream, "OK")?;
    attempts.0.remove(&uid);
    Ok(())
}

pub fn run() -> Result<()> {
    let listener = listenfd::ListenFd::from_env()
        .take_unix_listener(0)?
        .context("systemd-Socket fehlt")?;
    let engine = recognition::load(Path::new(MODELS))?;
    let mut attempts = Attempts::default();
    // The activation request is already queued before the receiver exists.
    let (first, _) = listener.accept()?;
    let (tx, rx) = mpsc::sync_channel(0);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // Reject concurrent requests instead of scanning for a stale client.
            if let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(stream) {
                break;
            }
        }
    });
    for mut stream in std::iter::once(first).chain(rx) {
        // Bound driver stalls as well as inference. systemd reactivates on demand.
        let (done, wait) = mpsc::channel::<()>();
        thread::spawn(move || {
            if let Err(mpsc::RecvTimeoutError::Timeout) = wait.recv_timeout(Duration::from_secs(16))
            {
                std::process::exit(1);
            }
        });
        if handle(&stream, &engine, &mut attempts).is_err() {
            let _ = writeln!(stream, "NO");
        }
        drop(done);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_peers_and_scopes() {
        let mut r = [b'K', 0, 0, 3, 232];
        assert_eq!(target(1000, r).unwrap(), (1000, "sha256"));
        assert!(target(1001, r).is_err());
        assert!(target(0, r).is_err());
        for kind in *b"LS" {
            r[0] = kind;
            assert!(target(1000, r).is_err());
            assert!(target(0, r).is_ok());
        }
        assert!(target(0, [b'L', 0, 0, 0, 0]).is_err());
        assert!(target(0, [b'X', 0, 0, 0, 1]).is_err());
    }
    #[test]
    fn limits_retries_across_connections_and_expires() {
        let mut attempts = Attempts::default();
        let now = Instant::now();
        for _ in 0..3 {
            attempts.begin(42, now).unwrap();
        }
        assert!(attempts.begin(42, now).is_err());
        attempts.begin(99, now).unwrap();
        attempts.begin(42, now + WINDOW).unwrap();
    }
    #[test]
    fn cancellation_closes_camera_attempt() {
        let (client, server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        connected(&server).unwrap();
        drop(client);
        assert!(connected(&server).is_err());
    }
}
