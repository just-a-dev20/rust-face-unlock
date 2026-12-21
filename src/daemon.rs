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
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

const WINDOW: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_millis(500);
const PEER_COOLDOWN: Duration = Duration::from_secs(1);
const LOCKOUT_THRESHOLD: u32 = 5;
const BASE_LOCKOUT_SECS: u64 = 300;
const MAX_LOCKOUT_SECS: u64 = 3600;
const STATE_FILE: &str = "/var/lib/rust-face-unlock/attempts.json";

#[derive(Default, Serialize, Deserialize)]
struct PersistedUser {
    consecutive_failures: u32,
    locked_until_unix: u64,
}

#[derive(Default)]
struct Attempts {
    state_path: Option<PathBuf>,
    recent: HashMap<u32, Vec<Instant>>,
    failures: HashMap<u32, PersistedUser>,
    peer_throttle: HashMap<u32, Instant>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Attempts {
    fn load(path: PathBuf) -> Self {
        let failures = fs::read(&path)
            .ok()
            .filter(|b| b.len() < 65536)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            state_path: Some(path),
            recent: HashMap::new(),
            failures,
            peer_throttle: HashMap::new(),
        }
    }

    fn persist(&self) {
        let Some(path) = &self.state_path else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        if !parent.is_dir() {
            return;
        }
        let Ok(mut temp) = NamedTempFile::new_in(parent) else {
            return;
        };
        if serde_json::to_writer(temp.as_file(), &self.failures).is_ok()
            && temp.as_file().sync_all().is_ok()
        {
            let _ = temp.persist(path);
        }
    }

    fn allow_peer(&mut self, peer: u32, now: Instant) -> bool {
        if peer == 0 {
            return true;
        }
        self.peer_throttle.retain(|_, until| now < *until);
        !self.peer_throttle.contains_key(&peer)
    }

    fn penalize_peer(&mut self, peer: u32, now: Instant) {
        if peer != 0 {
            self.peer_throttle.insert(peer, now + PEER_COOLDOWN);
        }
    }

    fn begin(&mut self, uid: u32, now: Instant, now_unix: u64) -> Result<()> {
        if let Some(state) = self.failures.get(&uid) {
            ensure!(
                now_unix >= state.locked_until_unix,
                "Gesichtsentsperrung vorübergehend gesperrt. Bitte Passwort verwenden."
            );
        }
        self.recent.retain(|_, times| {
            times.retain(|t| now.duration_since(*t) < WINDOW);
            !times.is_empty()
        });
        let times = self.recent.entry(uid).or_default();
        ensure!(times.len() < 3, "Bitte später erneut versuchen");
        times.push(now);
        // Record failure upfront so a stalling camera / watchdog exit still counts.
        let entry = self.failures.entry(uid).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= LOCKOUT_THRESHOLD {
            let exponent = (entry.consecutive_failures - LOCKOUT_THRESHOLD).min(4);
            let secs = BASE_LOCKOUT_SECS
                .saturating_mul(1u64 << exponent)
                .min(MAX_LOCKOUT_SECS);
            entry.locked_until_unix = now_unix.saturating_add(secs);
        }
        self.persist();
        Ok(())
    }

    fn succeed(&mut self, uid: u32) {
        self.recent.remove(&uid);
        self.failures.remove(&uid);
        self.peer_throttle.remove(&uid);
        self.persist();
    }
}

fn target(peer: u32, request: [u8; 5]) -> Result<(u32, &'static str)> {
    let [kind, a, b, c, d] = request;
    let uid = u32::from_be_bytes([a, b, c, d]);
    ensure!(uid != 0 && uid != u32::MAX, "Ungültiges Konto");
    let scope = match kind {
        b'K' if peer == uid => "sha256",
        b'L' if peer == 0 => "login",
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

fn read_request(stream: &mut &UnixStream, deadline: Instant) -> Result<[u8; 5]> {
    let mut request = [0u8; 5];
    let mut filled = 0;
    while filled < request.len() {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .context("Zeitüberschreitung")?;
        stream.set_read_timeout(Some(remaining))?;
        let n = stream.read(&mut request[filled..])?;
        ensure!(n > 0, "Verbindung getrennt");
        filled += n;
    }
    Ok(request)
}

fn handle(mut stream: &UnixStream, engine: &FaceEngine, attempts: &mut Attempts) -> Result<()> {
    let now = Instant::now();
    let peer = socket_peercred(stream)?.uid.as_raw();
    ensure!(
        attempts.allow_peer(peer, now),
        "Bitte später erneut versuchen"
    );
    let request = match read_request(&mut stream, now + REQUEST_TIMEOUT) {
        Ok(req) => req,
        Err(err) => {
            attempts.penalize_peer(peer, Instant::now());
            return Err(err);
        }
    };
    let (uid, scope) = match target(peer, request) {
        Ok(pair) => pair,
        Err(err) => {
            attempts.penalize_peer(peer, Instant::now());
            return Err(err);
        }
    };
    stream.set_nonblocking(true)?;
    connected(stream)?;
    let checked = match approved(uid, scope) {
        Ok(profile) => profile,
        Err(err) => {
            attempts.penalize_peer(peer, Instant::now());
            return Err(err);
        }
    };
    attempts.begin(uid, Instant::now(), unix_now())?;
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
    attempts.succeed(uid);
    Ok(())
}

pub fn run() -> Result<()> {
    let listener = listenfd::ListenFd::from_env()
        .take_unix_listener(0)?
        .context("systemd-Socket fehlt")?;
    let engine = recognition::load(Path::new(MODELS))?;
    let mut attempts = Attempts::load(PathBuf::from(STATE_FILE));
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
        r[0] = b'L';
        assert!(target(1000, r).is_err());
        assert_eq!(target(0, r).unwrap(), (1000, "login"));
        r[0] = b'S';
        assert!(target(0, r).is_err());
        assert!(target(1000, r).is_err());
        assert!(target(0, [b'L', 0, 0, 0, 0]).is_err());
        assert!(target(0, [b'X', 0, 0, 0, 1]).is_err());
    }
    #[test]
    fn limits_retries_escalates_and_persists_lockout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("attempts.json");
        let mut attempts = Attempts::load(path.clone());
        let now = Instant::now();
        let unix = 1_700_000_000;
        for _ in 0..3 {
            attempts.begin(42, now, unix).unwrap();
        }
        assert!(attempts.begin(42, now, unix).is_err());
        attempts.begin(99, now, unix).unwrap();
        attempts.begin(42, now + WINDOW, unix + 30).unwrap();
        attempts.begin(42, now + WINDOW, unix + 30).unwrap();
        // Reload simulates daemon restart / watchdog exit.
        let mut reloaded = Attempts::load(path);
        assert!(reloaded.begin(42, now + WINDOW * 2, unix + 60).is_err());
        reloaded
            .begin(42, now + WINDOW * 2, unix + 30 + BASE_LOCKOUT_SECS)
            .unwrap();
        reloaded.succeed(42);
        assert!(!reloaded.failures.contains_key(&42));
    }
    #[test]
    fn throttles_misbehaving_non_root_peers() {
        let mut attempts = Attempts::default();
        let now = Instant::now();
        assert!(attempts.allow_peer(1000, now));
        attempts.penalize_peer(1000, now);
        assert!(!attempts.allow_peer(1000, now));
        assert!(attempts.allow_peer(0, now));
        assert!(attempts.allow_peer(1000, now + PEER_COOLDOWN));
    }
}
