import base64
import os
import socket
import sys

PORT = int(os.environ.get("PORT", "7878"))
ORIGIN = "https://snake.example"


def connect(forwarded):
    stream = socket.create_connection(("127.0.0.1", PORT), timeout=10)
    key = base64.b64encode(os.urandom(16)).decode()
    stream.sendall(
        (
            "GET /v1/ws HTTP/1.1\r\nHost: localhost\r\n"
            f"Origin: {ORIGIN}\r\nX-Forwarded-For: {forwarded}\r\n"
            "Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        ).encode()
    )
    status = stream.recv(4096).split(b"\r\n", 1)[0].split()[1].decode()
    return stream, status


def open_many(forwarded, count):
    held, statuses = [], []
    for _ in range(count):
        stream, status = connect(forwarded)
        held.append(stream)
        statuses.append(status)
    return held, statuses


first, statuses = open_many("203.0.113.1", 64)
if set(statuses) != {"101"}:
    sys.exit(f"the first address: {statuses.count('101')} of 64 opened")
extra, status = connect("203.0.113.1")
if status != "429":
    sys.exit(f"the first address got a 65th connection: {status}")
second, statuses = open_many("203.0.113.2", 64)
if set(statuses) != {"101"}:
    sys.exit(f"the second address has no limit of its own: {statuses.count('101')} of 64 opened")
print("two addresses, each with its own limit")
