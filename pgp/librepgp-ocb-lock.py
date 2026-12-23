#!/usr/bin/env python3
"""Locks an unlocked version 5 key as draft-koch-librepgp-05 section 5.5.3 has
it for S2K usage 253 (OCB), which GnuPG doesn't write. The password is "1234".

    librepgp-ocb-lock.py vera.sec.asc vera-ocb.sec.asc

Needs the `cryptography` package, whose OCB is OpenSSL's.
"""
import base64
import hashlib
import os
import sys

from cryptography.hazmat.primitives.ciphers.aead import AESOCB3

AES256, OCB, SHA256, COUNT = 9, 2, 8, 0x60


def packets(armored):
    body = armored.split("\n\n", 1)[1].split("\n=")[0].split("\n-----")[0]
    data = base64.b64decode(body.replace("\n", ""))
    at = 0
    while at < len(data):
        header = data[at]
        assert header & 0xC0 == 0x80, "GnuPG writes old packet headers"
        size = 1 << (header & 3)
        length = int.from_bytes(data[at + 1 : at + 1 + size], "big")
        at += 1 + size
        yield header >> 2 & 15, data[at : at + length]
        at += length


def derive(password, salt):
    """The iterated and salted S2K."""
    count = (16 + (COUNT & 15)) << ((COUNT >> 4) + 6)
    block = salt + password
    return hashlib.sha256((block * (count // len(block) + 1))[:count]).digest()


def lock(tag, body):
    assert body[0] == 5, "not a version 5 key"
    end = 10 + int.from_bytes(body[6:10], "big")
    public, rest = body[:end], body[end:]
    assert rest[:2] == b"\0\0", "locked already"
    length = int.from_bytes(rest[2:6], "big")
    secret = rest[6 : 6 + length]
    assert len(rest) == 6 + length + 2
    salt, nonce = os.urandom(8), os.urandom(15)
    additional = bytes([0xC0 | tag, AES256, OCB]) + public
    locked = AESOCB3(derive(b"1234", salt)).encrypt(nonce, secret, additional)
    # An IV is as long as a block, of which OCB's nonce is all but an octet.
    fields = bytes([AES256, OCB, 3, SHA256]) + salt + bytes([COUNT]) + nonce + b"\0"
    return public + bytes([253, len(fields)]) + fields + len(locked).to_bytes(4, "big") + locked


out = b""
for tag, body in packets(open(sys.argv[1]).read()):
    if tag in (5, 7):
        body = lock(tag, body)
    out += bytes([0x80 | tag << 2 | 1]) + len(body).to_bytes(2, "big") + body
text = base64.encodebytes(out).decode()
with open(sys.argv[2], "w") as f:
    f.write(f"-----BEGIN PGP PRIVATE KEY BLOCK-----\n\n{text}-----END PGP PRIVATE KEY BLOCK-----\n")
