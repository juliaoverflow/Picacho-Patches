#!/bin/bash
# Has GnuPG and the crate open each other's messages, to the keys that
# ../librepgp-vectors.sh made in a directory (or ../crate/tests/librepgp).
#
#   run.sh <gpg> <directory> [messages each way, per subkey and cipher: 5]
#
# GnuPG 2.4 can't read Kyber keys: those are left out.
set -euo pipefail
[ $# -ge 2 ] || { sed -n 's/^# \{0,1\}//p' "$0" | sed -n 5p; exit 2; }
GPG=$(realpath "$1") KEYS=$(realpath "$2") COUNT=${3:-5}
cd "$(dirname "$0")"
cargo build -q --release
PROGRAM=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/release/librepgp-interop
H=$(mktemp -d /tmp/lpgp.XXXXXX)
trap 'GNUPGHOME=$H "$(dirname "$GPG")/gpgconf" --kill all || true; rm -rf "$H"' EXIT
export GNUPGHOME=$H
echo "auto-expand-secmem 100000" >"$H/gpg-agent.conf"
g() { "$GPG" --batch --yes --no-tty -q --trust-model always --pinentry-mode loopback --passphrase '' "$@" 2>/dev/null; }
PLAN=$KEYS/plan.txt

names=(vera walt xena yuri zoe)
"$GPG" --version | grep -q Kyber && names+=(kim lou mia pia)
there=0 back=0 sent=0 returned=0
for name in "${names[@]}"; do
    # What the crate writes is what GnuPG reads. But for RSA: 2.5.25 can't
    # read an unlocked version 5 RSA key, even one it wrote.
    "$PROGRAM" unlock "$KEYS/$name.sec.asc" 1234 "$H/$name.asc"
    if [ $name = zoe ]; then
        "$GPG" --batch -q --pinentry-mode loopback --passphrase 1234 --import "$KEYS/zoe.sec.asc" 2>/dev/null
    else
        g --import "$H/$name.asc"
    fi
    "$PROGRAM" encrypt "$KEYS/$name.pub.asc" "$PLAN" "$COUNT" "$H/$name.to"
    for message in "$H/$name.to".*; do
        sent=$((sent + 1))
        password=
        [ $name = zoe ] && password=1234
        if g --passphrase "$password" -d "$message" | cmp -s - "$PLAN"; then
            there=$((there + 1))
        else
            echo "GnuPG didn't open $(basename "$message")"
        fi
    done
    for subkey in $(g --with-colons -k "$name@example.org" |
        awk -F: '/^sub/ { use = $12 } /^fpr/ { if (use ~ /e/) print $10; use = "" }'); do
        for cipher in AES128 AES256; do
            for _ in $(seq "$COUNT"); do
                returned=$((returned + 1))
                g -o "$H/message" --cipher-algo $cipher -r "$subkey!" -e "$PLAN"
                if "$PROGRAM" decrypt "$H/$name.asc" "$H/message" 2>/dev/null | cmp -s - "$PLAN"; then
                    back=$((back + 1))
                else
                    echo "the crate didn't open GnuPG's to $name $subkey"
                fi
            done
        done
    done
done
"$GPG" --version | head -1
echo "GnuPG opened $there of $sent messages from the crate"
echo "the crate opened $back of $returned messages from GnuPG"
[ $there = $sent ] && [ $back = $returned ]
