"""A pytest plugin that tells provable what a test run does (`provable.lib.pytest`).

Each test's start and end is sent as an event on the channel provable gives a check's
command (the file `PROVABLE_EVENTS` names), named by pytest's node id. When the file
`PYTEST_SELECT` names is set, only the node ids it lists, one to a line, are run: what
provable asks of a check that declares `selectTests` (red runs only a fix's named tests).
With neither set, pytest runs as it would without it.
"""

import json
import os
import time


def _send(event):
    channel = os.environ.get("PROVABLE_EVENTS")
    if channel:
        with open(channel, "a") as sent:
            sent.write(json.dumps({"at_ms": int(time.time() * 1000), "event": event}) + "\n")


def pytest_collection_modifyitems(config, items):
    selected = os.environ.get("PYTEST_SELECT")
    if not selected:
        return
    with open(selected) as names:
        wanted = {name.strip() for name in names if name.strip()}
    config.hook.pytest_deselected(items=[item for item in items if item.nodeid not in wanted])
    items[:] = [item for item in items if item.nodeid in wanted]


def pytest_runtest_logstart(nodeid, location):
    _send({"kind": "test_started", "name": nodeid})


def pytest_runtest_logreport(report):
    if report.when == "call" or (report.when == "setup" and report.outcome != "passed"):
        outcome = {"passed": "passed", "failed": "failed", "skipped": "ignored"}[report.outcome]
        _send({"kind": "test", "name": report.nodeid, "outcome": outcome, "seconds": report.duration})
