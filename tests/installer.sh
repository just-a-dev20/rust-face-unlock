#!/usr/bin/env bash
# No network, root access, installed services or production signing key required.
set -euo pipefail
cd "$(dirname "$0")/.."
source ./install.sh
base=$(mktemp -d)
trap 'rm -rf -- "$base"' EXIT
current=$base/current
newer v0.10.0 v0.9.9
newer v1.0.0 v0.12.5
for invalid in v0.1.0 v0.0.9 v0.2.0-rc1 v01.2.3 'v1/../../x' garbage; do
    if newer "$invalid" v0.1.0; then fail "Accepted unsafe version: $invalid"; fi
done

cmp packaging/release-key.pem <(public_key)
openssl genpkey -algorithm Ed25519 -out "$base/test.key"
public_key() { openssl pkey -in "$base/test.key" -pubout; }
mkdir "$base/build"
test_release() {
    tag=$1
    work=$(mktemp -d "$base/.download.XXXXXXXX")
    echo "$tag" > "$base/build/VERSION"
    tar -C "$base/build" -czf "$work/archive" VERSION
    openssl pkeyutl -sign -inkey "$base/test.key" -rawin -in "$work/archive" -out "$work/signature"
}

test_release v0.1.0
verify_archive
activate_release
test_release v0.2.0
printf 'corrupt' >> "$work/archive"
if (verify_archive) >/dev/null 2>&1; then fail "Accepted corrupted archive"; fi
[[ ! -e $work/files && $(cat "$current/VERSION") == v0.1.0 ]]
test_release v0.1.0
tag=v0.2.0
if (verify_archive) >/dev/null 2>&1; then fail "Accepted a relabelled release"; fi
[[ $(cat "$current/VERSION") == v0.1.0 ]]
for v in v0.2.0 v0.3.0; do
    test_release "$v"
    verify_archive
    activate_release
    [[ $(cat "$current/VERSION") == "$v" ]]
done
[[ -d $base/v0.2.0 && ! -e $base/v0.1.0 ]]
echo 'Version checks, signature verification, version binding and atomic switch passed.'

# Simulate GitHub's release redirect. Only canonical stable tags are valid.
(
    download() {
        [[ ${!#} == "$releases/latest" ]] || return 1
        printf '%s' "$redirect"
    }
    redirect="$releases/tag/v0.1.1"
    [[ $(latest) == v0.1.1 ]]
    for redirect in "$releases/latest" "$releases/tag/v0.2.0-rc.1" "https://example.org/tag/v1.0.0"; do
        if latest; then fail "Accepted unexpected redirect: $redirect"; fi
    done
    download() { return 22; }
    if latest; then fail "Accepted failed request"; fi
)
echo 'Anonymous GitHub release lookup passed.'
