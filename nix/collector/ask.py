"""Asks the machine's collector to follow a process, as a run does:

    ask.py observe|observe+usage PROCESS OUT

Standard input is the lease: each line renews it, and its end closes it. What the collector
answers is written to OUT as it comes, which may be part of a line. Once all of it is there,
OUT.whole is made: whoever reads the lines waits for that.
"""

import os
import socket
import sys
import threading

what, process, out = sys.argv[1:]
collector = socket.socket(socket.AF_UNIX)
collector.connect("/run/provable-collector/collector.sock")
collector.sendall(f"{what}\0{process}\0\0".encode())


def lease():
    # Read from the descriptor: Python aborts when it ends while a thread like this one is
    # inside sys.stdin, and it may end first, once the collector has refused.
    while os.read(0, 1 << 16):
        collector.sendall(b"r")
    collector.shutdown(socket.SHUT_WR)


threading.Thread(target=lease, daemon=True).start()
with open(out, "wb", buffering=0) as file:
    while some := collector.recv(1 << 16):
        file.write(some)
open(f"{out}.whole", "wb").close()
