#!/usr/bin/env bash
# Standalone bootstrap and systemd updater for the signed Linux release.
set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C
umask 022
releases=https://github.com/just-a-dev20/rust-face-unlock/releases
base=/usr/local/lib/rust-face-unlock
current=$base/current
unit=rust-face-unlock-update
version_pattern='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'

fail() { printf 'Fehler: %s\n' "$*" >&2; exit 1; }

public_key() {
    cat <<'KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAWy0hCvWTjjxb3wUOjeNPQRX5z/+WZ70t58s5M4u/cyg=
-----END PUBLIC KEY-----
KEY
}

dependencies() {
    # Install runtime packages only. The signed release already contains the KCM.
    if command -v apt-get >/dev/null; then
        apt-get update
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            ca-certificates curl openssl coreutils util-linux gzip tar libpam-modules \
            libkscreenlocker6 kde-config-screenlocker systemsettings pkexec polkit-kde-agent-1 \
            libkf6kcmutils-bin libkf6kcmutilsquick6 qt6-svg-plugins qml6-module-org-kde-kirigami \
            qml6-module-org-kde-kcmutils qml6-module-qtquick-controls qml6-module-qtquick-layouts \
            qml6-module-qtquick-templates qml6-module-qtquick-window qml6-module-qtqml-workerscript
    elif command -v pacman >/dev/null; then
        pacman -S --needed --noconfirm ca-certificates curl openssl coreutils util-linux \
            gzip tar pam kscreenlocker systemsettings polkit-kde-agent kcmutils kirigami qt6-svg qt6-declarative
    elif command -v dnf >/dev/null; then
        dnf install -y ca-certificates curl openssl coreutils util-linux gzip tar pam kscreenlocker \
            plasma-systemsettings polkit-kde kf6-kcmutils kf6-kirigami qt6-qtsvg qt6-qtdeclarative
    else
        fail "Unterstützt werden Debian/Ubuntu, Arch und Fedora mit Plasma 6."
    fi
}

# Ignore curlrc and follow HTTPS redirects only. No account or API token needed.
download() {
    curl -q -fsSL --proto '=https' --retry 3 --connect-timeout 15 --max-time 300 "$@"
}

latest() {
    local url version
    url=$(download --head --output /dev/null --write-out '%{url_effective}' "$releases/latest") || return 1
    version=${url#"$releases/tag/"}
    [[ $version =~ $version_pattern ]] || return 1
    printf '%s\n' "$version"
}

newer() {
    [[ $1 =~ $version_pattern && $2 =~ $version_pattern && $1 != "$2" ]] &&
        [[ $(printf '%s\n' "$1" "$2" | sort -V | tail -1) == "$1" ]]
}

verify_archive() {
    public_key > "$work/key.pem"
    openssl pkeyutl -verify -pubin -inkey "$work/key.pem" -rawin \
        -in "$work/archive" -sigfile "$work/signature" || fail "Release-Signatur ungültig."
    mkdir "$work/files"
    tar -xzf "$work/archive" --no-same-owner -C "$work/files"
    [[ $(cat "$work/files/VERSION") == "$tag" ]] || fail "Tag und signierte Version stimmen nicht überein."
}

prepare_models() {
    local hash name directory
    local url=https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models
    mkdir "$work/files/models"
    while read -r hash name; do
        case "$name" in
            face_detection_yunet_*.onnx) directory=face_detection_yunet ;;
            face_recognition_sface_*.onnx) directory=face_recognition_sface ;;
            *) fail "Unbekanntes Modell: $name" ;;
        esac
        if [[ -f $current/models/$name && $(sha256sum < "$current/models/$name") == "$hash  -" ]]; then
            cp "$current/models/$name" "$work/files/models/$name"
        else
            download "$url/$directory/$name" -o "$work/files/models/$name"
        fi
    done < "$work/files/models.sha256"
    (cd "$work/files/models" && sha256sum --strict -c ../models.sha256)
}

prepare_release() {
    local file="rust-face-unlock-$tag-linux-x86_64.tar.gz"
    printf 'Lade %s …\n' "$file"
    download --max-filesize 134217728 "$releases/download/$tag/$file" -o "$work/archive"
    download --max-filesize 64 "$releases/download/$tag/$file.sig" -o "$work/signature"
    verify_archive
    [[ $("$work/files/rust-face-unlock" --version) == "rust-face-unlock ${tag#v}" ]] ||
        fail "Inkompatibles Programm. Benötigt Linux x86_64 und glibc ab 2.39."
    local libs
    libs=$(ldd "$work/files/kcm_faceunlock.so" 2>&1)
    [[ $libs != *"not found"* ]] || fail "Inkompatible Qt-/KDE-Bibliotheken: $libs"
    prepare_models
}

# One rename switches the CLI, KCM, models and updater together.
activate_release() {
    local previous dir
    previous=$(readlink "$current" || :)
    # An interrupted upgrade may have stopped between the two renames.
    if [[ -d $base/$tag && $tag != "$previous" && -f $base/$tag/VERSION ]]; then
        rm -rf -- "${base:?}/${tag:?}"
    fi
    [[ ! -e $base/$tag ]] || fail "Zielversion existiert bereits: $tag"
    chmod 755 "$work/files"
    mv "$work/files" "$base/$tag"
    ln -s "$tag" "$work/current"
    mv -Tf "$work/current" "$current"
    for dir in "$base"/v*; do
        if [[ ${dir##*/} =~ $version_pattern && $dir != "$base/$tag" && $dir != "$base/$previous" ]]; then
            rm -rf -- "$dir"
        fi
    done
}

plugin_dir() {
    local dir
    for dir in /usr/lib{,/x86_64-linux-gnu,64}/qt6/plugins/plasma/kcms/systemsettings; do
        if [[ -d $dir ]]; then printf '%s\n' "$dir"; return; fi
    done
    fail "Qt-6-Verzeichnis für Plasma-Systemeinstellungen fehlt."
}

link_files() {
    local target source
    while read -r source target; do
        # Older signed releases only support the original pam_exec path.
        if [[ $1 == apply && ! -f $current/pam_rust_face_unlock.so ]]; then
            case "$source" in
                pam_rust_face_unlock.so|rust-face-unlock.conf|rust-face-unlock.service|rust-face-unlock.socket) continue ;;
            esac
        fi
        if [[ $action == --uninstall ]]; then
            if [[ $(readlink "$target" || :) == "$current/$source" ]]; then rm -- "$target"; fi
        else
            mkdir -p "${target%/*}"
            if [[ -e $target || -L $target ]]; then
                [[ $(readlink "$target" || :) == "$current/$source" ]] ||
                    fail "$target existiert bereits. Manuelle Installation zuerst entfernen."
            elif [[ $1 == apply ]]; then
                ln -s "$current/$source" "$target"
            fi
        fi
    done <<LINKS
rust-face-unlock /usr/local/bin/rust-face-unlock
rust-face-unlock-admin /usr/local/libexec/rust-face-unlock-admin
pam_rust_face_unlock.so /usr/local/lib/security/pam_rust_face_unlock.so
rust-face-unlock.conf /usr/lib/sysusers.d/rust-face-unlock.conf
rust-face-unlock.service /etc/systemd/system/rust-face-unlock.service
rust-face-unlock.socket /etc/systemd/system/rust-face-unlock.socket
models /usr/local/share/rust-face-unlock
kcm_faceunlock.so $plugins/kcm_faceunlock.so
kcm_faceunlock.desktop /usr/share/applications/kcm_faceunlock.desktop
org.rustfaceunlock.policy /usr/share/polkit-1/actions/org.rustfaceunlock.policy
install.sh /usr/local/sbin/rust-face-unlock-update
LINKS
}

install_timer() {
    install -m644 "$current/$unit.service" "$current/$unit.timer" /etc/systemd/system/
    systemctl daemon-reload
    systemctl enable --now "$unit.timer"
    if [[ -f $current/pam_rust_face_unlock.so ]]; then
        systemd-sysusers rust-face-unlock.conf
        systemctl enable --now rust-face-unlock.socket
        systemctl try-restart rust-face-unlock.service
    fi
}

check_pam_refs() {
    local file
    for file in /etc/pam.d/* /usr/lib/pam.d/*; do
        [[ -f $file && $file != /etc/pam.d/kde-face ]] || continue
        if grep -qE 'pam_rust_face_unlock\.so' "$file"; then
            fail "PAM-Referenz gefunden in $file. Bitte zuerst entfernen."
        fi
    done
}

refresh_units() {
    local name changed=0
    for name in "$unit.service" "$unit.timer"; do
        if [[ -f $current/$name ]] && ! cmp -s "$current/$name" "/etc/systemd/system/$name"; then
            install -m644 "$current/$name" "/etc/systemd/system/$name"
            changed=1
        fi
    done
    if [[ $(readlink /etc/systemd/system/rust-face-unlock.service || :) == "$current/rust-face-unlock.service" ]]; then
        changed=1
    fi
    if (( changed )); then
        systemctl daemon-reload
        if [[ $(readlink /etc/systemd/system/rust-face-unlock.service || :) == "$current/rust-face-unlock.service" ]]; then
            systemctl try-restart rust-face-unlock.service
        fi
    fi
}

uninstall() {
    [[ -f $current/VERSION && -f $base/plugins ]] || fail "Keine verwaltete Installation."
    check_pam_refs
    systemctl disable --now "$unit.timer"
    if [[ $(readlink /etc/systemd/system/rust-face-unlock.socket || :) == "$current/rust-face-unlock.socket" ]]; then
        systemctl disable --now rust-face-unlock.socket
        systemctl stop rust-face-unlock.service
    fi
    if cmp -s "$current/kde-face" /etc/pam.d/kde-face || cmp -s "$current/kde-face-native" /etc/pam.d/kde-face; then
        rm /etc/pam.d/kde-face
    fi
    plugins=$(cat "$base/plugins")
    link_files remove
    rm -f "/etc/systemd/system/$unit.service" "/etc/systemd/system/$unit.timer"
    systemctl daemon-reload
    rm -rf -- "$base"
    echo "Programm entfernt. Persönliche Profile und Freigaben bleiben erhalten."
}

main() {
    action=${1:---install}
    if [[ $# == 0 && ${0##*/} == rust-face-unlock-update ]]; then action=--update; fi
    case "$action" in
        --install|--check|--update|--uninstall) ;;
        -h|--help) echo "install.sh [--install | --check | --update | --uninstall]"; return ;;
        *) fail "Unbekannte Option: $action" ;;
    esac
    if (( EUID != 0 )); then exec sudo -- /bin/bash "$0" "$action"; fi
    cd /
    [[ $(uname -m) == x86_64 && $(uname -s) == Linux ]] || fail "Dieses Release benötigt Linux x86_64."
    if [[ $action == --install ]]; then
        [[ -d /run/systemd/system ]] || fail "systemd muss aktiv sein."
        dependencies
        install -d -m755 "$base" /etc/rust-face-unlock
    else
        [[ -f $base/plugins ]] || fail "Bitte zuerst ./install.sh ausführen."
    fi
    exec 9>"$base/.lock"
    flock -n 9 || fail "Ein anderer Installationsvorgang läuft."
    if [[ $action == --uninstall ]]; then uninstall; return; fi
    if [[ $action == --install ]]; then
        plugins=$(plugin_dir)
        link_files check
    fi
    tag=$(latest) || fail "Das neueste stabile GitHub-Release konnte nicht ermittelt werden."
    installed=v0.0.0
    if [[ -f $current/VERSION ]]; then installed=$(cat "$current/VERSION"); fi
    [[ $installed =~ $version_pattern ]] || fail "Ungültiger lokaler Versionsstand."
    printf 'Installiert: %s | GitHub: %s\n' "$installed" "$tag"
    if [[ $action == --check ]]; then return; fi
    if newer "$tag" "$installed"; then
        work=$(mktemp -d "$base/.download.XXXXXXXX")
        trap 'rm -rf -- "$work"' EXIT
        prepare_release
        activate_release
    elif [[ $action != --install ]]; then
        echo "Kein neueres stabiles Release verfügbar."
        return
    fi
    if [[ $action == --install ]]; then
        printf '%s\n' "$plugins" > "$base/plugins"
        link_files apply
        install_timer
    else
        refresh_units
    fi
    rm -f -- "$base/uid" # No longer needed since v0.1.1.
    echo "Installiert. KDE-Systemeinstellungen neu öffnen → Gesichtsentsperrung."
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then main "$@"; fi
