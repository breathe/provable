"""Moves known numbers of bytes over the network, for what is counted to be held to:

    moved.py serve V4 V6      answers on both addresses until it is stopped
    moved.py use V4 V6        asks both, moves more over the machine's own loopback, and
                              says what it received from the others and sent them

"""

import json
import socket
import sys
import threading

STREAM, DATAGRAM = 7001, 7002
GIVEN, TAKEN = 1_000_000, 3_000_000
ASKED, ANSWERED = b"a" * 300, b"b" * 400


def kind(address):
    return socket.AF_INET6 if ":" in address else socket.AF_INET


def read(connection, size):
    # Looked at first and then read: it is received once.
    connection.recv(1000, socket.MSG_PEEK)
    while size > 0:
        some = connection.recv(min(size, 1 << 16))
        assert some, f"{size} bytes short"
        size -= len(some)


def streams(address, ready):
    listener = socket.create_server((address, STREAM), family=kind(address))
    ready.release()
    while True:
        connection, _ = listener.accept()
        with connection:
            read(connection, GIVEN)
            connection.sendall(b"t" * TAKEN)


def datagrams(address, ready):
    listener = socket.socket(kind(address), socket.SOCK_DGRAM)
    listener.bind((address, DATAGRAM))
    ready.release()
    while True:
        _, asker = listener.recvfrom(1000)
        listener.sendto(ANSWERED, asker)


def serve(addresses):
    ready = threading.Semaphore(0)
    for address in addresses:
        for answer in (streams, datagrams):
            threading.Thread(target=answer, args=(address, ready), daemon=True).start()
    for _ in range(2 * len(addresses)):
        ready.acquire()


def use(address):
    with socket.create_connection((address, STREAM)) as connection:
        connection.sendall(b"g" * GIVEN)
        read(connection, TAKEN)
    # Not connected: each message says where it goes, and where it came from.
    with socket.socket(kind(address), socket.SOCK_DGRAM) as asker:
        asker.sendto(ASKED, (address, DATAGRAM))
        asker.recvfrom(1000)


what, *addresses = sys.argv[1:]
if what == "serve":
    serve(addresses)
    print("serving", flush=True)
    threading.Event().wait()
else:
    own = ["127.0.0.1", "::1"]
    serve(own)
    for address in own + addresses:
        use(address)
    each = len(addresses)
    print(json.dumps([each * (TAKEN + len(ANSWERED)), each * (GIVEN + len(ASKED))]))
