## Rust Face Unlock 0.1.1

Installation und automatische Updates funktionieren jetzt ohne GitHub-Anmeldung. Der Installer lädt das signierte Archiv und die Signatur per HTTPS. Die GitHub CLI wird nicht mehr benötigt. Die Prüfung der Signatur und der Modellprüfsummen bleibt aktiv.

Wenn der bisherige Updater von v0.1.0 nach einer Anmeldung fragt, führe das neue `install.sh` einmal aus. Gesichtsprofil und Freigabe bleiben dabei erhalten.

### Installation

Linux x86_64 mit systemd, glibc ab 2.39, OpenSSL 3, Qt ab 6.8, KDE Frameworks 6 und KScreenLocker mit dem Dienst `kde-face` (z. B. Plasma 6.8). Paketlisten für Debian/Ubuntu, Arch und Fedora sind enthalten.

Lade `install.sh` aus diesem Release herunter, prüfe die Datei und führe sie als normaler Plasma-Benutzer aus.

```bash
bash install.sh
```

Der Installer installiert Laufzeitpakete, prüft das signierte Programmarchiv, lädt die beiden Modelle aus dem OpenCV Zoo und richtet tägliche Updates ein. Öffne anschließend **Systemeinstellungen → Sicherheit und Datenschutz → Gesichtsentsperrung**. PAM wird erst nach der ausdrücklichen Aktivierung eingerichtet.

Die [Anleitung zu v0.1.1](https://github.com/just-a-dev20/rust-face-unlock/blob/v0.1.1/README.md) beschreibt Voraussetzungen, Modelllizenzen, Signaturprüfung und Deinstallation.

### Grenzen

Die Kopfbewegung bietet keine zertifizierte Lebenderkennung. Reale RGB-/IR-Hardware und der vollständige Entsperrvorgang wurden noch nicht getestet. Behalte für den ersten Test einen zweiten Zugang zum System.
