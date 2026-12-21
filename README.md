<p align="center">
  <img src="assets/icon.svg" width="96" height="96" alt="">
</p>

<h1 align="center">rust-face-unlock</h1>

<p align="center">Local RGB + infrared face unlock for KDE Plasma</p>

Experimentelle Gesichtserkennung für den KDE-Plasma-Sperrbildschirm unter Linux.
**RGB und Infrarot sind beide erforderlich.** Fällt eine Kamera aus oder passt
nur eines der beiden Gesichter, verweigert das Programm die Freigabe. Die
Passwortanmeldung von Plasma bleibt separat verfügbar.

Die Kameraaufnahme, Bildverarbeitung, ONNX-Inferenz, Profilverwaltung und
Prüfung laufen lokal in Rust. Der separate PAM-Dienst `kde-face` nutzt wahlweise einen
systemd-Dienst mit eigenem PAM-Modul oder den bisherigen Helfer über
[pam_exec](https://man7.org/linux/man-pages/man8/pam_exec.8.html).
Die [automatische Suche mit paralleler Passworteingabe](#automatische-erkennung-und-passwort-gleichzeitig)
benötigt die mitgelieferten Plasma-Patches.

## Automatische Installation und Updates

Lade [install.sh aus dem aktuellen Release](https://github.com/just-a-dev20/rust-face-unlock/releases/latest/download/install.sh)
herunter oder verwende die Datei aus einem vertrauenswürdigen Checkout.
Lies vor der Installation die [Modellhinweise](#bauen-und-einrichten).
Starte das Skript als normaler Plasma-Benutzer mit sudo-Rechten.

```bash
bash install.sh
```

Der Installer ist für Linux **x86_64 mit systemd** und einer vorhandenen
Plasma-6-Sitzung vorgesehen. Das Binärpaket benötigt glibc ab 2.39, Qt ab 6.8,
KF6 und OpenSSL 3. Für den Sperrbildschirm brauchst du die separate Methode
`kde-face`, wie sie Plasma 6.8 bereitstellt. Ältere Plasma-Versionen können
das Einstellungsmodul anzeigen, ohne diese Methode zu unterstützen.

Das Skript verwendet APT (Debian/Ubuntu), pacman (Arch) oder DNF (Fedora)
und installiert die Laufzeitabhängigkeiten. Ein Compiler wird für den
Binärrelease nicht benötigt. Entferne eine manuelle Installation zuerst
mit den zugehörigen Make-Zielen.

**Ab v0.1.1 funktionieren Installation und tägliche Updates ohne GitHub-Konto.**
Der Installer lädt die signierten Dateien direkt über HTTPS. Wenn du v0.1.0
schon automatisch installiert hast, kannst du das aktuelle `install.sh` einmal
mit `bash install.sh` starten. Dies aktualisiert auch den alten Updater, wenn
er wegen einer fehlenden GitHub-Anmeldung nicht mehr funktioniert.

Nach der Installation öffne **Systemeinstellungen → Sicherheit und Datenschutz
→ Gesichtsentsperrung** oder `kcmshell6 kcm_faceunlock`. Folge den
[Einrichtungsschritten](#profil-in-den-systemeinstellungen-einrichten).
Die Installation selbst verändert keine PAM-Regeln.

### Aktualisierungen verwalten

Der systemweite Timer prüft täglich mit bis zu einer Stunde zufälliger
Verzögerung das [neueste veröffentlichte GitHub-Release](https://github.com/just-a-dev20/rust-face-unlock/releases/latest).
Akzeptiert werden ausschließlich höhere Versionen im Format `vX.Y.Z`.
Entwürfe und Vorabversionen bleiben außen vor. Die folgenden Befehle
prüfen den Versionsstand, aktualisieren sofort oder zeigen das Protokoll an.

```sh
sudo /usr/local/sbin/rust-face-unlock-update --check
sudo /usr/local/sbin/rust-face-unlock-update --update
systemctl list-timers rust-face-unlock-update.timer
journalctl -u rust-face-unlock-update.service
```

Mit `sudo systemctl disable --now rust-face-unlock-update.timer` schaltest du
automatische Updates aus. `sudo systemctl enable --now rust-face-unlock-update.timer`
schaltet sie wieder ein.

Der Installer prüft die Ed25519-Signatur des Archivs vor dem Entpacken sowie
die Version, die dynamischen Bibliotheken des KDE-Moduls und die SHA-256-Werte
der Modelle vor der Umschaltung. Er tauscht den Link
`/usr/local/lib/rust-face-unlock/current` atomar aus und behält die vorherige
Version. Bei einem fehlgeschlagenen Download oder einer ungültigen Signatur
bleibt die bisherige Version aktiv. Starte die Systemeinstellungen nach
einem Update neu. Gesichtsprofile und PAM-Regeln werden bei Updates nicht
überschrieben.

### Erstinstallation überprüfen

Um auch das Installationsskript vor dem Start zu prüfen, lade zusätzlich
`install.sh.sig` und `release-key.pem` herunter. Vergleiche den Fingerabdruck
des öffentlichen Schlüssels mit einer vertrauenswürdigen Kopie. Der
SHA-256-Wert der PEM-Datei lautet
`1ab5d655a17402bd8e76453ede87aaaa6bece07c2594129106e33744f6501599`.

```sh
sha256sum release-key.pem
openssl pkeyutl -verify -pubin -inkey release-key.pem -rawin -in install.sh -sigfile install.sh.sig
```

### Automatische Installation entfernen

Lösche zuerst dein Profil in den Systemeinstellungen, wenn du auch die
biometrischen Daten und die zugehörige Freigabe entfernen möchtest. Der
folgende Befehl entfernt das Programm systemweit, den Timer und die
unveränderte projektspezifische PAM-Datei. Persönliche Profile, Freigaben
und installierte Distributionspakete bleiben erhalten.

```sh
sudo /usr/local/sbin/rust-face-unlock-update --uninstall
```

## Voraussetzungen für den manuellen Build

- KScreenLocker mit separater Gesichtsanmeldung und einem Sperrbildschirm, der
  die PAM-Hinweise anzeigt. Die Anleitung bezieht sich auf den
  [Dienst in Plasma 6.8](https://github.com/KDE/kscreenlocker/blob/Plasma/6.8/greeter/worker/CMakeLists.txt)
  und die [Option Face](https://github.com/KDE/kscreenlocker/blob/Plasma/6.8/greeter/pamauthenticatormodel.cpp).
  Distributionen können den Dienst anders benennen oder deaktivieren. Bei
  fehlender Unterstützung bleibt der CLI-Test möglich. Die PAM-Datei für
  `kde` und globale PAM-Regeln unverändert lassen.
- Zwei gleichzeitig nutzbare, ungespiegelte V4L2-Videoknoten mit monotonen
  Zeitstempeln. Beide Kameras müssen auf dasselbe Gesicht gerichtet sein.
  Eine kombinierte Laptopkamera mit zwei Videoknoten ist geeignet.
- Aktuelles Rust stable mit Cargo, C-Compiler, libclang, Linux-UAPI-Header,
  GNU Make, curl, coreutils und Linux-PAM mit `pam_exec.so`. Unter Debian sind
  die zusätzlichen Build-Pakete unter anderem `build-essential libclang-dev
  linux-libc-dev curl`. Kein Python oder installiertes OpenCV erforderlich.

| Kamera | Unterstützte V4L2-Formate |
| --- | --- |
| RGB | MJPG, YUYV |
| Nahinfrarot | GREY, Y10, Y12, Y16 (ungepackt, Little Endian) |

Das Programm fordert 640 × 480 Pixel an. Der Treiber darf eine andere Auflösung
zwischen 160 × 120 und 1920 × 1080 wählen. Die Kamera muss die benötigte
IR-Beleuchtung selbst bereitstellen. Das Programm steuert keinen IR-Emitter an.

## Bauen und einrichten

Im Projektverzeichnis ausführen. `make models` lädt die vorgegebenen Versionen
von [YuNet](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet)
und [SFace](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_recognition_sface)
aus dem OpenCV Zoo herunter. Bitte vorab die Modelllizenzen und die
[Hinweise zu den Trainingsdaten](https://github.com/hasandotprayoga/face-core/blob/main/DISCLAIMER.md)
prüfen. Die SHA-256-Prüfsummen werden bei Installation und Modellstart geprüft.

### Einrichtung in den KDE-Systemeinstellungen

Das native [KDE-Einstellungsmodul](https://develop.kde.org/docs/features/configuration/kcm/)
verwendet Qt 6.6+, Kirigami und KDE Frameworks 6. Die Oberfläche ist in QML
geschrieben. Eine kleine C++-Klasse verbindet sie mit KDE und startet das
Rust-Programm. Kameras, Profil, Prüfung und administrativer Helfer bleiben
in Rust.

Zusätzlich zu den allgemeinen Voraussetzungen brauchst du einen C++-Compiler,
CMake ab 3.22, Extra CMake Modules, die Qt- und KF6-Entwicklungspakete sowie
Polkit mit einem laufenden Authentifizierungsagenten. Unter Debian mit Plasma
und aktueller Rust-Toolchain kannst du das Modul so installieren.

```sh
sudo apt install build-essential libclang-dev linux-libc-dev curl cmake \
  extra-cmake-modules qt6-base-dev qt6-declarative-dev qt6-svg-plugins \
  libkf6kcmutils-dev libkf6config-dev libkf6coreaddons-dev \
  qml6-module-org-kde-kirigami qml6-module-org-kde-kcmutils \
  qml6-module-qtquick-controls qml6-module-qtquick-layouts pkexec polkit-kde-agent-1
make models
make kcm
sudo make install-kcm
```

`install-kcm` installiert auch das Rust-Programm, die Modelle und die
Polkit-Regeln. Dabei wird noch kein PAM-Dienst eingerichtet. Starte die
Systemeinstellungen neu und öffne **Sicherheit und Datenschutz →
Gesichtsentsperrung**. Die Suche nach „Gesichtsentsperrung“ oder
„Face Unlock“ führt ebenfalls zum Modul. Dieser Befehl öffnet es direkt.

```sh
kcmshell6 kcm_faceunlock
```

#### Profil in den Systemeinstellungen einrichten

1. Wähle die Farb- und die tatsächliche IR-Kamera. **Aktualisieren** liest
   die Geräteliste neu ein. Die Aufnahme beginnt erst mit **Gesicht aufnehmen**.
2. Folge den Hinweisen. Für die Aufnahme sind fünf Bildpaare und eine
   Kopfbewegung nötig. **Abbrechen** beendet den Kameraprozess.
3. Probiere **Erkennung testen** auch mit jeweils einer verdeckten Kamera.
   Der Test muss dann scheitern. Führe zum Abschluss einen erfolgreichen
   Test mit beiden Kameras durch.
4. Wähle **Aktivieren** nur bei einem KScreenLocker mit `kde-face`.
   [Polkit](https://polkit.pages.freedesktop.org/polkit/pkexec.1.html)
   fragt bei Bedarf nach administrativer Bestätigung. Der Helfer legt den
   separaten PAM-Dienst an, sofern er fehlt, und gibt die Prüfsumme des
   getesteten Profils für dein Konto frei. Eine fremde PAM-Konfiguration
   wird nicht überschrieben. Das Modul setzt anschließend die Option
   `[Authenticators] Face` in `kscreenlockerrc`.
5. Melde dich bei Bedarf neu an und wähle am Sperrbildschirm die
   Gesichtsanmeldung. Halte beim ersten Versuch eine zweite Sitzung mit
   Administrationszugang bereit.

**Deaktivieren** blendet die Methode für dein Konto aus. Das Profil und die
Freigabe bleiben erhalten. **Profil löschen** entfernt beides nach Bestätigung.
Der systemweite PAM-Dienst bleibt für andere Konten verfügbar. Diese
Schritte ersetzen die manuelle Einrichtung unten.

## Automatische Erkennung und Passwort gleichzeitig

Für die automatische Suche beim Aufwecken sind **zwei Änderungen an Plasma 6.8**
nötig. Das Installationsskript ersetzt keine KDE-Pakete. Ohne diese Änderungen
bleibt die Auswahl „Gesicht“ im normalen Sperrbildschirm erhalten.

1. Baue die Pakete deiner Distribution für KScreenLocker und plasma-desktop
   mit den folgenden Patches neu. Wende jeden Patch im richtigen Quellbaum
   vor dem Build an. Die Patches beziehen sich auf die Zweige
   [KScreenLocker](https://github.com/KDE/kscreenlocker/tree/Plasma/6.8)
   und [plasma-desktop](https://github.com/KDE/plasma-desktop/tree/Plasma/6.8).
   Verwende auf einem Testsystem beide passenden Pakete und das
   Plasma-Standarddesign. Halte eine zweite Sitzung zur Wiederherstellung bereit.

   ```sh
   # Aus dem Verzeichnis dieses Projekts mit zwei Plasma-Quellbäumen
   patch -d /pfad/zu/kscreenlocker -p1 < plasma/kscreenlocker.patch
   patch -d /pfad/zu/plasma-desktop -p1 < plasma/plasma-desktop.patch
   ```

2. Aktiviere nach erfolgreichem Profiltest **Beim Aufwecken automatisch nach
   meinem Gesicht suchen**. Der Schalter setzt `[Authenticators] AutomaticFace`
   in `kscreenlockerrc`. Er ist standardmäßig aus. Wähle die Passwortmethode,
   falls zuletzt eine Smartcard oder ein Fingerabdruck ausgewählt war.
3. Sperre den Bildschirm und blende das Passwortfeld ein oder wecke den
   Rechner aus dem Ruhezustand. Die zusätzliche Prüfung startet einmal,
   zeigt den aktuellen Hinweis und verlangt weiterhin die zufällige Kopfdrehung.
   Tippen, Ausblenden, Methodenwechsel und Suspend beenden den Versuch.
   Prüfe auch das Entsperren mit Passwort bei verdeckter oder fehlender Kamera.

### Systemdienst

Neue Binärinstallationen mit dem nativen PAM-Modul richten den Socket ein.
Nach einem automatischen Update von 0.1.1 das neue Installationsskript einmal
manuell ausführen. Für einen manuellen Build zusätzlich zu den KCM-Paketen
unter Debian folgende Befehle verwenden.

```sh
sudo apt install libpam0g-dev libsystemd-dev
make models kcm pam
sudo make install-kcm install-service
systemctl status rust-face-unlock.socket
```

Bei der ersten Aktivierung ohne vorhandene PAM-Regel wählt das Modul den
nativen Dienst, wenn Socket und PAM-Modul installiert sind. Ein bereits
eingerichtetes `kde-face` bleibt unverändert. Für die Umstellung zuerst bei
**allen** betroffenen Konten die Gesichtsanmeldung deaktivieren. Nur wenn
`cmp packaging/kde-face /etc/pam.d/kde-face` die alte Projektdatei bestätigt,
diese mit `sudo make uninstall-pam` entfernen. Danach jedes Profil in den
Systemeinstellungen erneut testen und aktivieren. CLI und `make install-pam`
richten weiterhin die ursprüngliche Variante mit `pam_exec` ein.

Der Socket `/run/rust-face-unlock.sock` startet `rust-face-unlock serve` mit
eigenem Dienstkonto und Videozugriff. Die Modelle bleiben im Speicher. Die
Kameras öffnen sich nur für einen Versuch. Der Dienst prüft die lokale
Peer-UID, für die Bildschirmsperre auch das aktive Konto an `seat0`. Prozesse
dieses Kontos können ebenfalls einen Versuch anfordern. Nach drei erfolglosen
Versuchen in 30 Sekunden müssen ältere Versuche aus dem Zeitfenster fallen.
Nach fünf aufeinanderfolgenden Fehlversuchen wird die Gesichtsentsperrung
persistent unter `/var/lib/rust-face-unlock/attempts.json` vorübergehend
gesperrt (5 Minuten, verdoppelnd bis 1 Stunde); auch ein Watchdog-Neustart
löscht diesen Zähler nicht. Die Passwortmethode bleibt verfügbar.

Bei der Freigabe wird eine **unverschlüsselte** Kopie des geprüften Profils
unter `/etc/rust-face-unlock/<UID>.json` angelegt (root, Dienstgruppe, 0640).
Der Dienst liest keine Dateien im Home-Verzeichnis und prüft die Freigabe
vor und nach dem Vergleich. Die Einrichtung überträgt verkleinerte RGB-Bilder
nur über die lokale Pipe an das Einstellungsmodul. Das Löschen der Datei im
Home-Verzeichnis allein widerruft die Kopie nicht. **Profil löschen** entfernt
auch die Systemkopie und alle Freigaben. Vor einem Kontowechsel oder einer
Wiedervergabe der UID die Daten unbedingt entfernen.

### Optionale lokale Anmeldung

Nur für Tests auf einem separaten System. Diese Option ist standardmäßig aus.
Weder der Installer noch die Einstellungen ändern die PAM-Regeln für andere
Dienste. Für den Einsatz braucht es **beide** Freigaben. Die frühere
`sudo`-Option wurde entfernt, da `sudo` standardmäßig `PAM_SILENT` setzt und
der Prompt keinen Befehlsbezug bietet.

- Ein Administrator erlaubt genau das getestete Profil. Dazu die bestehende
  root-eigene Datei `/etc/rust-face-unlock/<UID>.sha256` im selben Verzeichnis
  als `<UID>.login` kopieren. Zum Widerruf die Kopie löschen. Nach einem
  Profilwechsel stimmt die alte Prüfsumme nicht mehr.
- In der lokalen PAM-Konfiguration von `sddm` oder `plasmalogin` das Modul als
  alternative Authentifizierung einbinden:
  `/usr/local/lib/security/pam_rust_face_unlock.so login`.
  Den Kontrollfluss des Distributionsstapels prüfen. Pflichtprüfungen wie
  Kontosperren und zusätzliche Faktoren müssen erhalten bleiben. Bei einem
  Fehler muss der reguläre Passwortpfad erreichbar sein. Keine globalen Regeln
  ändern. Vor der Deinstallation diese Einträge wieder entfernen.

Die Prüfung beginnt erst, wenn der Anmeldebildschirm PAM für das ausgewählte
Konto aufruft. Die Oberfläche muss PAM-Hinweise darstellen können. Das Modul
liefert kein Passwort für verschlüsselte Home-Verzeichnisse oder KWallet.
SSH und das Root-Konto werden nicht unterstützt.

## Alternative Einrichtung über die Kommandozeile

```sh
make build
make models
sudo make install
rust-face-unlock cameras
```

`install` legt Programm und Modelle unter `/usr/local` sowie das Verzeichnis
`/etc/rust-face-unlock` für Freigaben an. PAM bleibt zunächst unverändert.

### 1. Kameras auswählen und Gesicht aufnehmen

`cameras` zeigt Geräte mit passenden Pixelformaten. **IR?** bedeutet, dass
der Videoknoten Graustufen liefert. Das Format allein beweist keine
Infrarotempfindlichkeit. Prüfe die Zuordnung anhand der Hardware und der
Herstellerangaben. Viele Kameras haben zusätzliche Metadatenknoten.

Beispiel für RGB auf `/dev/video0` und echtes IR auf `/dev/video2`.
Beide Befehle als eigener Benutzer ohne sudo ausführen.

```sh
rust-face-unlock enroll 0 2
rust-face-unlock verify
```

Schau zuerst geradeaus. Nach fünf geeigneten Bildpaaren fordert das Programm
dich auf, den Kopf leicht nach links oder rechts zu drehen und anschließend
wieder geradeaus zu schauen. Halte jede Position bis zur nächsten Meldung.
Erst nach erfolgreicher Prüfung speichert `enroll` das Profil.

Teste `verify` auch mit jeweils **einer abgedeckten Kamera** und mit
unbewegtem Kopf. Diese Versuche müssen scheitern. Die Prüfung wartet bis zu
zehn Sekunden auf die Bewegung. Bei dunklen Bildern, unscharfen Gesichtern
oder fehlender IR-Beleuchtung kann die Erkennung scheitern.

### 2. Profil freigeben

Nach erfolgreichem `verify` erscheint für ein neues Profil ein Befehl mit
seiner SHA-256-Prüfsumme. Führe diesen Befehl nach den Tests aus. Er schreibt
nur die Prüfsumme nach `/etc/rust-face-unlock/<UID>.sha256`. Die Datei muss
für dich lesbar sein und ebenso wie ihr Verzeichnis root gehören. Andere
Benutzer dürfen sie nicht ändern können.

```sh
rust-face-unlock status
```

Fahre erst fort, wenn „Profil für PAM freigegeben“ erscheint und die beiden
Kameras stimmen. Nach einem Gerätewechsel, einer Änderung der Videonummern
oder einer erneuten Aufnahme sind ein neues Profil und eine neue Freigabe
erforderlich.

### 3. In KDE aktivieren

Führe diesen Schritt nur auf einem System mit dem separaten Dienst
`kde-face` aus. Halte für den ersten Test eine zweite Sitzung mit
Administrationszugang bereit. Die Installation bricht ab, wenn der Dienst
unter `/etc/pam.d` oder `/usr/lib/pam.d` bereits existiert.

```sh
sudo make install-pam
kwriteconfig6 --file kscreenlockerrc --group Authenticators --key Face --type bool true
```

Nach einer erneuten Anmeldung den Bildschirm sperren und die
Gesichtsanmeldung auswählen. Folge den Hinweisen auf dem Sperrbildschirm.
Falls sie fehlen, wähle das Passwort und prüfe Plasma-Version und
Sperrbildschirmdesign. Der PAM-Helfer beendet sich nach spätestens
16 Sekunden. Der normale Passwortdienst wird nicht bearbeitet.

## Sicherheitsgrenzen und Datenschutz

- Die Prüfung verwendet fünf Bildpaare zur Bildung zweier eigener
  Merkmalsvektoren. Pro Aufnahme darf nur ein ausreichend großes, scharfes
  Gesicht erkannt werden. Die Zeitstempel eines Bildpaares dürfen höchstens
  120 ms auseinanderliegen. Virtuelle Geräte unter `/sys/devices/virtual`
  werden abgewiesen.
- Beide Vergleiche müssen jeweils mindestens 0,55 Kosinusähnlichkeit erreichen.
  Die Prüfung verlangt zwei zufällig gewählte Kopfdrehungen mit zufälliger
  Haltedauer (2–3 Bildpaare), bricht bei einer bestätigten Drehung in die
  falsche Richtung ab und prüft die Übereinstimmung von Blickrichtung,
  Position und Größe zwischen RGB- und IR-Kamera. Die Schwellen sind
  experimentell und wurden nicht für deine Kamera oder echte IR-Daten kalibriert.
- **Keine zertifizierte Lebenderkennung.** Beide Sensoren erfassen dieselbe
  biometrische Eigenschaft. Es gibt keine Tiefenmessung oder kryptografische
  Sensorprüfung. Gezielte Täuschungen mit Video, Masken oder manipulierten
  Geräten bleiben möglich. Nur die Variante mit `pam_exec` begrenzt keine aufeinanderfolgenden
  Versuche über mehrere Aufrufe hinweg. Für hohe Schutzanforderungen die
  Gesichtsanmeldung deaktiviert lassen. Siehe auch die
  [NIST-Hinweise zu biometrischer Authentifizierung](https://pages.nist.gov/800-63-4/sp800-63b.html#biometrics).
- Im Profil `~/.rust-face-unlock/profile-v1.json` stehen Gerätekennungen und
  beide Merkmalsvektoren unverschlüsselt. Verzeichnis und Datei sind privat
  (0700 und 0600). Es werden keine Kamerabilder gespeichert oder übertragen.
  Die Prüfsumme schützt vor unbemerktem Austausch des Profils. Sie bietet
  keinen Schutz bei einer kompromittierten Sitzung oder Root-Zugriff.

## Manuelle Installation deaktivieren und entfernen

Bei Verwendung des Systemdienstes zuerst alle optionalen PAM-Einträge
entfernen und die Profile in den Systemeinstellungen löschen. Anschließend
`sudo make uninstall-pam` und `sudo make uninstall-service` ausführen.
Für die Variante mit `pam_exec` zuerst die Gesichtsanmeldung abschalten, die
Freigabe widerrufen und das lokale Profil löschen. So lässt sich auch ein
Profil vor einer erneuten Aufnahme entfernen.

```sh
kwriteconfig6 --file kscreenlockerrc --group Authenticators --key Face --type bool false
sudo rm -f "/etc/rust-face-unlock/$(id -u).sha256"
rust-face-unlock remove
```

Hast du das Einstellungsmodul installiert, entferne es vor dem Hauptprogramm
mit `sudo make uninstall-kcm` im selben Build-Verzeichnis. Das Modul und die
Polkit-Regeln sind systemweit installiert.

Nur wenn niemand auf dem Rechner das Programm mehr verwendet, im
Projektverzeichnis zusätzlich die systemweiten Dateien entfernen. Wurde
PAM nie eingerichtet, entfällt der erste Befehl. Eine nachträglich
bearbeitete PAM-Datei wird nicht automatisch gelöscht.

```sh
sudo make uninstall-pam
sudo make uninstall
```

## Tests

```sh
tests/installer.sh
make pam
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
make test-models
```

Der letzte Befehl lädt zusätzlich drei OpenCV-Testbilder nach
`target/fixtures`. Er prüft die echten Modelle anhand von Farbbildern und
daraus erzeugten Graustufenbildern. Ein Test mit echten RGB- und IR-Sensoren
am Plasma-Sperrbildschirm bleibt erforderlich.


## Release erstellen

Für neue Binärreleases die Version in `Cargo.toml`, `Cargo.lock` und
`kcm/CMakeLists.txt` aktualisieren und die Release-Notizen anpassen.
`packaging/build-release.sh --build` baut und testet die Anwendung und sammelt
die Lizenztexte der Rust-Abhängigkeiten. Das Signieren erfolgt getrennt mit
`RFU_SIGNING_KEY=/pfad/zum/schluessel packaging/build-release.sh --sign`
(oder kombiniert mit `--all`). Zusätzlich zu den Build-Werkzeugen benötigt das
Skript `jq` und binutils. Die Ausgaben stehen in `target/dist/`. Veröffentliche
nur die zur neuen Version gehörenden Assets unter dem passenden Tag `vX.Y.Z`.

Der private Ed25519-Schlüssel sollte außerhalb des Build-Systems liegen (bzw.
passwortgeschützt oder auf einem Hardware-Token) und niemals in Build-Skripten
mit Drittanbietercode ungeschützt erreichbar sein. Der Signierschritt prüft die
Übereinstimmung mit `packaging/release-key.pem` und dem im Installer verankerten
Schlüssel. Bewahre eine geschützte Sicherungskopie des privaten Schlüssels auf
und lade ihn niemals in ein Release hoch.
