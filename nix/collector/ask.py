"""Asks the machine's collector to follow a process, as a run does:

    ask.py observe|observe+usage PROCESS OUT

Standard input is the lease: each line renews it, and its end closes it. What the collector
answers is written to OUT as it comes.
"""

import socket
import sys
import threading

what, process, out = sys.argv[1:]
collector = socket.socket(socket.AF_UNIX)
collector.connect("/run/provable-collector/collector.sock")
collector.sendall(f"{what}\0{process}\0\0".encode())


def lease():
    for _ in sys.stdin.buffer:
        collector.sendall(b"r")
    collector.shutdown(socket.SHUT_WR)


threading.Thread(target=lease, daemon=True).start()
with open(out, "wb", buffering=0) as file:
    while some := collector.recv(1 << 16):
        file.write(some)
