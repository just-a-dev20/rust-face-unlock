#!/usr/bin/env bash
# Build release assets locally and sign them in a separate step.
# Keep the signing key off the build machine (or passphrase-protected / hardware-backed).
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
mode=${1:---all}
case "$mode" in
    --build|--sign|--all) ;;
    *) echo "Usage: build-release.sh [--build | --sign | --all]" >&2; exit 1 ;;
esac
[[ $(uname -m) == x86_64 && $(uname -s) == Linux ]]
tag=v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
out=$PWD/target/dist
archive="rust-face-unlock-$tag-linux-x86_64.tar.gz"

if [[ $mode == --build || $mode == --all ]]; then
    cmp packaging/release-key.pem <(sed -n '/^-----BEGIN PUBLIC KEY-----$/,/^-----END PUBLIC KEY-----$/p' install.sh)
    tests/installer.sh
    make kcm pam
    cargo test --release --locked
    make test-models
    [[ $(target/release/rust-face-unlock --version) == "rust-face-unlock ${tag#v}" ]]
    mkdir -p "$out"
    temp=$(mktemp -d "$PWD/target/release-build.XXXXXXXX")
    trap 'rm -rf -- "$temp"' EXIT
    export DESTDIR=$temp/stage
    cmake --install target/kcm
    package=$temp/package
    mkdir -p "$package/licenses"
    printf '%s\n' "$tag" > "$package/VERSION"
    install -m755 target/release/rust-face-unlock target/release/rust-face-unlock-admin install.sh "$package/"
    install -m755 target/release/pam_rust_face_unlock.so "$package/"
    install -m644 packaging/kde-face-native packaging/rust-face-unlock.{socket,conf} plasma/*.patch "$package/"
    install -m644 "$(find "$DESTDIR" -name kcm_faceunlock.so -print -quit)" "$package/"
    install -m644 "$DESTDIR/usr/share/applications/kcm_faceunlock.desktop" packaging/kde-face \
        packaging/*.policy packaging/*.service packaging/*.timer models.sha256 README.md "$package/"
    strip --strip-unneeded "$package"/rust-face-unlock{,-admin} "$package/kcm_faceunlock.so"
    if readelf -d "$package/kcm_faceunlock.so" | grep -E 'RUNPATH|RPATH'; then
        echo "Build path in KCM, refusing to publish" >&2
        exit 1
    fi

    # Include the licensing information shipped with the locked Rust dependencies.
    cargo metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu > "$temp/metadata"
    jq -r '.packages[] | select(.source) | [.name, .version, .license, .repository, (.authors|join(", "))] | @tsv' \
        "$temp/metadata" > "$package/licenses/crates.tsv"
    shopt -s nullglob
    while IFS= read -r manifest; do
        dir=${manifest%/*}
        name=${dir##*/}
        files=("$dir"/{LICENSE,License,LICENCE,COPYING,NOTICE,UNLICENSE,license,licence}*)
        case "$name" in
            nom-language-*) files+=("$dir"/../nom-[0-9]*/LICENSE*) ;;
            v4l2-sys-mit-*) files+=("$dir"/../v4l-[0-9]*/LICENSE*) ;;
            tract-extra-*|tract-transformers-*) files+=("$dir"/../tract-core-*/LICENSE*) ;;
        esac
        mkdir "$package/licenses/$name"
        for file in "${files[@]}"; do cp -R "$file" "$package/licenses/$name/"; done
        [[ -n $(ls -A "$package/licenses/$name") ]] || { echo "Missing license: $name" >&2; exit 1; }
    done < <(jq -r '.packages[] | select(.source) | .manifest_path' "$temp/metadata")

    tar --sort=name --owner=0 --group=0 --numeric-owner -C "$package" -czf "$out/$archive" .
    cp install.sh packaging/release-key.pem "$out/"
fi

if [[ $mode == --sign || $mode == --all ]]; then
    key=${RFU_SIGNING_KEY:-}
    [[ -n $key ]] || { echo "Set RFU_SIGNING_KEY to sign artifacts (prefer an offline or passphrase-protected key)." >&2; exit 1; }
    cmp packaging/release-key.pem <(openssl pkey -in "$key" -pubout)
    cmp packaging/release-key.pem <(sed -n '/^-----BEGIN PUBLIC KEY-----$/,/^-----END PUBLIC KEY-----$/p' "$out/install.sh")
    cd "$out"
    for asset in "$archive" install.sh; do
        openssl pkeyutl -sign -inkey "$key" -rawin -in "$asset" -out "$asset.sig"
        openssl pkeyutl -verify -pubin -inkey release-key.pem -rawin -in "$asset" -sigfile "$asset.sig"
    done
    sha256sum "$archive" "$archive.sig" install.sh install.sh.sig release-key.pem > SHA256SUMS
    echo "Release $tag signed: $out"
else
    echo "Release $tag built (unsigned): $out"
fi
