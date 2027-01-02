"""Fixture-only bounded zlib decoder for Git's synthetic loose object bytes."""
import hashlib
import sys
import time
import zlib

mode, oid, input_argument, header_argument, body_argument, ms_argument = sys.argv[1:]
max_input, max_header, max_body, ms = map(int, (input_argument, header_argument, body_argument, ms_argument))
deadline = time.monotonic() + ms / 1000
raw = sys.stdin.buffer.raw           # no additional BufferedReader prefetch
d = zlib.decompressobj()
pulled, pending = 0, b""


def check():
    if time.monotonic() >= deadline:
        raise ValueError("decoder deadline")


def piece(output_cap):
    global pulled, pending
    check()
    if output_cap <= 0:
        raise ValueError("decoded cap")
    data, pending = pending, b""
    if not data and not d.eof and pulled < max_input:
        data = raw.read(min(16, max_input - pulled))
        pulled += len(data)
    chunk = d.decompress(data, output_cap)
    pending = d.unconsumed_tail
    check()
    if not chunk and not data and not d.eof:
        raise ValueError("incomplete stream")
    return chunk


header = bytearray()
while not header.endswith(b"\0"):
    if len(header) >= max_header or d.eof:
        raise ValueError("invalid header")
    header.extend(piece(1))           # never decode a payload byte in this phase
body = bytearray()
if mode == "body":
    # max_body includes a single private overflow probe; the extra byte is
    # never copied to stdout, and excess/truncation or checksum errors refuse.
    while not d.eof:
        body.extend(piece(max_body - len(body)))
    if len(body) + 1 != max_body or pending or d.unused_data or pulled != max_input:
        raise ValueError("body size or stream boundary")
    if hashlib.sha1(bytes(header) + body).hexdigest() != oid:
        raise ValueError("different Git object")
elif mode != "header" or max_body != 0:
    raise ValueError("invalid fixture mode")
check()
sys.stdout.buffer.write(f"{pulled} {len(header)} {len(body)}\n".encode() + header + body)
