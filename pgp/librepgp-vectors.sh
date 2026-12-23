#!/bin/bash
# Makes the throwaway keys and messages of crate/tests/librepgp again (see
# LIBREPGP.md), and prints their fingerprints for the test's tables. Keys are
# random, so nothing comes out the same twice.
#
#   librepgp-vectors.sh <gpg 2.4> <gpg 2.5> <empty directory>
#
# Not made here: vera-ocb.sec.asc (librepgp-ocb-lock.py), and the two
# zeros-*.sec.asc, picked from many keys (see LIBREPGP.md).
set -euo pipefail
[ $# = 3 ] || { sed -n 's/^# \{0,1\}//p' "$0" | sed -n 5p; exit 2; }
GPG4=$1 GPG5=$2 OUT=$(realpath "$3")
[ -d "$OUT" ] && [ -z "$(ls -A "$OUT")" ] || { echo "$OUT has to be an empty directory" >&2; exit 2; }

# A short path: the agent's socket is in it.
H=$(mktemp -d /tmp/lpgp.XXXXXX)
stop() {
    GNUPGHOME=$H/4 "$(dirname "$GPG4")/gpgconf" --kill all || true
    GNUPGHOME=$H/5 "$(dirname "$GPG5")/gpgconf" --kill all || true
    rm -rf "$H"
}
trap stop EXIT
mkdir -m 700 "$H/4" "$H/5"
# Kyber's secret keys are over the agent's usual secure memory.
echo "auto-expand-secmem 100000" >"$H/5/gpg-agent.conf"

run() { # version gpg args...
    local v=$1 gpg=$2
    shift 2
    GNUPGHOME=$H/$v "$gpg" --batch --yes --no-tty -q --trust-model always \
        --compliance=gnupg --pinentry-mode loopback --passphrase "${PW-}" \
        --faked-system-time '20260105T120000!' "$@" \
        2> >(grep -v 'compatibility\|overridden\|faked\|revocation cert\|created$' >&2)
}
g4() { run 4 "$GPG4" "$@"; }
g5() { run 5 "$GPG5" "$@"; }
fpr() { "$1" --with-colons -k "$2@example.org" | awk -F: '/^fpr/ { print $10; exit }'; }
# The fingerprints of a key's encryption subkeys.
subkeys() {
    g5 --with-colons -k "$1@example.org" |
        awk -F: '/^sub/ { use = $12 } /^fpr/ { if (use ~ /e/) print $10; use = "" }'
}

key() { # gpg Name primary subkey:use...
    local g=$1 name=$2 primary=$3 file=${2,,} f s
    shift 3
    $g --quick-gen-key "$name <$file@example.org>" "$primary" cert,sign never
    f=$(fpr "$g" "$file")
    for s in "$@"; do $g --quick-add-key "$f" "${s%:*}" "${s#*:}" never; done
    $g --armor --export "$file@example.org" >"$OUT/$file.pub.asc"
    $g --armor --export-secret-keys "$file@example.org" >"$OUT/$file.sec.asc"
}
key g4 Vera ed25519/v5 cv25519/v5:encr ed25519/v5:sign
PW=1234 key g5 Walt ed448 cv448:encr
key g5 Xena nistp256/v5 brainpoolP384r1/v5:encr cv25519/v5:encr nistp521/v5:encr
key g5 Yuri ed25519 cv448:encr
PW=1234 key g4 Zoe rsa2048/v5 rsa2048/v5:encr
PW=1234 key g5 Kim ed25519 kyber768_cv25519:encr
key g5 Lou ed448 kyber1024_cv448:encr
key g5 Mia ed25519 cv25519:encr kyber768_bp256:encr
PW=1234 key g5 Pia ed25519/v5 kyber1024_bp384:encr
key g5 Ned ed25519 kyber1024_bp512:encr
for name in vera zoe; do PW=1234 g5 --import "$OUT/$name.sec.asc"; done

cd "$H"
printf 'Meet at noon.\nBring the plans -- all of them.\n- Vera \n' >plan.txt
cp plan.txt "$OUT/"
# The date goes into version 5 signatures.
touch -d '2026-01-02T03:04:05Z' plan.txt

signed() { # gpg name
    local g=$1 name=$2
    shift 2
    set -- -u "$name@example.org"
    $g "$@" --armor -o "$OUT/$name.binary.sig.asc" --detach-sign plan.txt
    $g "$@" --armor --textmode -o "$OUT/$name.text.sig.asc" --detach-sign plan.txt
    $g "$@" -o "$OUT/$name.clear.asc" --clear-sign plan.txt
    $g "$@" --armor -z 0 -o "$OUT/$name.inline.asc" --sign plan.txt
    $g "$@" --armor --textmode -o "$OUT/$name.inline-text.asc" --sign plan.txt
}
signed g4 vera
PW=1234 signed g5 walt
signed g5 xena
PW=1234 signed g4 zoe
# One message by a version 4 key and a version 5 one.
g5 -u yuri@example.org -u xena@example.org --armor -o "$OUT/two.inline.asc" --sign plan.txt

to() { # gpg file recipient args...
    local g=$1 file=$2 who=$3
    shift 3
    $g --armor -o "$OUT/to-$file.asc" "$@" -r "$who" -e plan.txt
}
to g4 vera vera@example.org -u vera@example.org -s
PW=1234 to g5 walt walt@example.org -u walt@example.org -s
to g5 yuri yuri@example.org
to g4 zoe zoe@example.org
to g5 hidden vera@example.org --throw-keyids
to g5 all vera@example.org -r walt@example.org -r xena@example.org -r yuri@example.org -r zoe@example.org
to g5 kyber-all kim@example.org -r lou@example.org -r mia@example.org -r pia@example.org -r yuri@example.org
for name in xena kim lou mia pia; do
    i=0
    for f in $(subkeys $name); do
        i=$((i + 1))
        to g5 $name-$i "$f!"
    done
done
to g5 kim-aes128 "$(subkeys kim)!" --cipher-algo AES128

for name in vera walt xena yuri zoe kim lou mia pia ned; do
    echo "$name"
    g5 --with-colons --show-keys --with-subkey-fingerprint "$OUT/$name.pub.asc" |
        awk -F: '/^fpr/ { print "    " tolower($10) }'
done
