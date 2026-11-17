# Copyright (C) 2026 Ryan Dewsnap
# SPDX-License-Identifier: AGPL-3.0-or-later

"""A stand-in for the FnSpeak iPhone app's side of the phone link, for testing
a Mac or PC that has "Let my iPhone dictate" on. It speaks the protocol as
apps/mac/Sources/FnSpeak/PhoneLink describes it: TLS 1.2 with a pre-shared
key (identity fnspeak-link, TLS_PSK_WITH_AES_128_GCM_SHA256), one request
per connection, a 4-byte big-endian length, a JSON header, then 16-bit PCM.

Needs Python 3.13 or later (for ssl's PSK support). It isn't the iPhone app:
it does what that app's code is inferred to do from the listener's code.

    python scripts/phone-link-client.py "fnspeak://pair?name=…&host=…&port=…&key=…" ping
    python scripts/phone-link-client.py CODE dictate clip.wav [--rate 48000] [--text-before "Dear Sam,"]
    python scripts/phone-link-client.py CODE --host 127.0.0.1 dictate clip.wav

The code is the "Pairing code as text" from the iPhone tab. --host overrides
the code's host (say, 127.0.0.1 on the same machine). Prints the answer as JSON.
"""

import argparse
import base64
import json
import socket
import ssl
import struct
import sys
import urllib.parse
import wave

IDENTITY = "fnspeak-link"
CIPHER = "PSK-AES128-GCM-SHA256"
# OpenSSL's SSL_OP_NO_EXTENDED_MASTER_SECRET, to try the older key derivation.
OP_NO_EXTENDED_MASTER_SECRET = 1 << 0


def read_code(code):
    """The pairing code's fields, and the key as bytes."""
    url = urllib.parse.urlsplit(code)
    if url.scheme != "fnspeak" or url.netloc != "pair":
        raise SystemExit("That isn't a pairing code (fnspeak://pair?…).")
    fields = dict(urllib.parse.parse_qsl(url.query))
    key = base64.urlsafe_b64decode(fields["key"] + "=" * (-len(fields["key"]) % 4))
    if len(key) != 32:
        raise SystemExit(f"The key is {len(key)} bytes, not 32.")
    return fields, key


def connect(host, port, key, ems=True, timeout=120):
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.maximum_version = ssl.TLSVersion.TLSv1_2
    context.set_ciphers(CIPHER)
    context.set_psk_client_callback(lambda hint: (IDENTITY, key))
    if not ems:
        context.options |= OP_NO_EXTENDED_MASTER_SECRET
    raw = socket.create_connection((host, port), timeout=timeout)
    return context.wrap_socket(raw)


def receive(conn, n):
    data = b""
    while len(data) < n:
        chunk = conn.recv(n - len(data))
        if not chunk:
            raise ConnectionError(f"the connection closed after {len(data)} of {n} bytes")
        data += chunk
    return data


def send_request(conn, header, audio=b""):
    body = json.dumps(header).encode()
    conn.sendall(struct.pack(">I", len(body)) + body + audio)


def read_answer(conn):
    (length,) = struct.unpack(">I", receive(conn, 4))
    return json.loads(receive(conn, length))


def request(host, port, key, header, audio=b"", ems=True):
    with connect(host, port, key, ems=ems) as conn:
        send_request(conn, header, audio)
        return read_answer(conn)


def wav_pcm(path, rate=None):
    """A WAV file's 16-bit mono samples, resampled to `rate` if asked."""
    with wave.open(path) as w:
        if w.getsampwidth() != 2:
            raise SystemExit("The WAV file isn't 16-bit.")
        frames = w.readframes(w.getnframes())
        source_rate, channels = w.getframerate(), w.getnchannels()
    samples = list(struct.unpack(f"<{len(frames) // 2}h", frames))
    if channels > 1:
        samples = [sum(samples[i : i + channels]) // channels for i in range(0, len(samples), channels)]
    rate = rate or source_rate
    if rate != source_rate:
        # Linear interpolation is plenty for a test.
        count = len(samples) * rate // source_rate
        step = source_rate / rate
        out = []
        for i in range(count):
            x = i * step
            j = int(x)
            a = samples[j]
            b = samples[min(j + 1, len(samples) - 1)]
            out.append(int(a + (b - a) * (x - j)))
        samples = out
    return struct.pack(f"<{len(samples)}h", *samples), rate


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("code", help="the pairing code, fnspeak://pair?…")
    parser.add_argument("--host", help="connect here instead of the code's host")
    parser.add_argument("--no-ems", action="store_true", help="don't offer the extended master secret")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("ping")
    dictate = sub.add_parser("dictate")
    dictate.add_argument("wav")
    dictate.add_argument("--rate", type=int, help="send at this sample rate (resampled)")
    dictate.add_argument("--text-before", default="")
    dictate.add_argument("--app-name", default="Notes")
    args = parser.parse_args()

    fields, key = read_code(args.code)
    host = args.host or fields["host"]
    port = int(fields["port"])
    if args.command == "ping":
        header, audio = {"v": 1, "type": "ping"}, b""
    else:
        audio, rate = wav_pcm(args.wav, args.rate)
        header = {
            "v": 1,
            "type": "dictate",
            "audio_bytes": len(audio),
            "sample_rate": rate,
            "encoding": "pcm_s16le",
            "text_before": args.text_before,
            "app_name": args.app_name,
        }
    answer = request(host, port, key, header, audio, ems=not args.no_ems)
    print(json.dumps(answer, ensure_ascii=False))
    return 0 if answer.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main())
