#!/bin/sh
# Signs RPM packages, and checks the signatures against the public key that
# users import.
#
# Usage: sign-rpm.sh <public key> <package>...
#
# Set GPG_SIGNING_KEY to the armored private key, and GPG_SIGNING_PASSPHRASE to
# its passphrase. The key goes in a temporary keyring, not the user's own.
set -eu
umask 077

if [ $# -lt 2 ]; then
    echo "Usage: sign-rpm.sh <public key> <package>..." >&2
    exit 1
fi
if [ -z "${GPG_SIGNING_KEY:-}" ] || [ -z "${GPG_SIGNING_PASSPHRASE:-}" ]; then
    echo "Set GPG_SIGNING_KEY and GPG_SIGNING_PASSPHRASE" >&2
    exit 1
fi
public_key=$1
shift

work=$(mktemp -d)
trap 'gpgconf --kill gpg-agent || true; rm -rf "$work"' EXIT
export GNUPGHOME="$work/gnupg"
mkdir "$GNUPGHOME" "$work/rpmdb"

fingerprint=$(gpg --batch --with-colons --show-keys "$public_key" | awk -F: '$1 == "fpr" { print $10; exit }')
printf '%s\n' "$GPG_SIGNING_KEY" | gpg --batch --quiet --import
if ! gpg --batch --list-secret-keys "$fingerprint" > /dev/null 2>&1; then
    echo "GPG_SIGNING_KEY isn't the private key of $public_key" >&2
    exit 1
fi

printf '%s\n' "$GPG_SIGNING_PASSPHRASE" > "$work/passphrase"
rpmsign --addsign \
    --define "_gpg_name $fingerprint" \
    --define "_gpg_sign_cmd_extra_args --batch --pinentry-mode loopback --passphrase-file $work/passphrase" \
    "$@"

rpm --dbpath "$work/rpmdb" --initdb
rpmkeys --dbpath "$work/rpmdb" --import "$public_key"
for package in "$@"; do
    # An unsigned package passes the check too, but without "signatures".
    result=$(rpmkeys --dbpath "$work/rpmdb" --checksig "$package") || true
    echo "$result"
    case "$result" in
        *"signatures OK") ;;
        *)
            echo "$package isn't signed correctly" >&2
            exit 1
            ;;
    esac
done
