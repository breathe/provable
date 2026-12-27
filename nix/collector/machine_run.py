

def first(record, name):
    """The first thing named `name` anywhere in a record."""
    if isinstance(record, dict):
        if name in record:
            return record[name]
        record = list(record.values())
    if isinstance(record, list):
        for part in record:
            found = first(part, name)
            if found is not None:
                return found
    return None


def stolen():
    """The seconds this machine's processors were kept from it, by what it runs on."""
    return int(machine.succeed("grep '^cpu ' /proc/stat").split()[8]) / 100


with subtest("a real run of provable is observed"):
    machine.succeed("su - asker -c 'cp -rL /etc/observed_fixture fixture && chmod -R u+w fixture'")
    stolen_before = stolen()
    print(machine.succeed("su - asker -c 'cd fixture && provable prove --observe 2>&1'"))
    stolen_meanwhile = stolen() - stolen_before
    step = json.loads(machine.succeed("cat /home/asker/fixture/.provable/runs/*/steps/*_step.json"))
    print(json.dumps(step, indent=1))
    observed = step["output"]["observed"]
    assert observed["observer"] == "provable-collector", observed
    assert observed["covers"] == ["fork", "exec", "exit", "open", "look", "usage"], observed
    assert observed["follows"] == ["descendants"], observed
    # The proof: a file named `probe_` and 234 letters, in the run's folder, whole.
    assert observed["proven_path_bytes"] > 240, observed
    assert observed["processes"] >= 1 and observed["opens"] >= 4, observed
    assert not observed["lost"] and not observed["behind"], observed
    assert observed.get("unread", 0) == 0, observed
    paths = {path: how for path, how in observed["paths"]}
    # A file of the machine's own that a check is shown.
    assert "r" in paths.get("/etc/group", ""), paths
    # Nothing in the store is listed: a link into it is reported as the file it leads to.
    assert not [path for path in paths if "-" in path.split("/")[1][:33] and len(path.split("/")[1]) > 33], paths
    # Looked for and not there, opened or only asked about: a check is not shown the machine's
    # files, so that is one answer on every machine. It is counted, and is not among what
    # the step reached.
    assert not [path for path in paths if path.startswith("/etc/observed_")], paths
    assert observed["refused"] >= 2, observed
    # Asked about and not opened: one that was there, and one that was not.
    assert observed["looks"] > 0, observed
    assert "s" in paths.get("/etc/passwd", ""), paths
    # What it used: counted by the collector to the step's end, and near what the system
    # itself counts for the command. The step is a loop that holds a processor for part of a
    # second, which is over before the collector's own next count. The collector counts how
    # long a process had a processor, and the system leaves out what was stolen meanwhile
    # by a busy machine this one runs on.
    used, counted = observed["used"], step["output"]["usage"]
    seconds = counted["user_seconds"] + counted["system_seconds"]
    near = 0.1 + 0.2 * seconds
    assert used["whole"] is True, used
    assert seconds > 0.1 and -near <= used["cpu_seconds"] - seconds <= near + stolen_meanwhile, (
        used,
        counted,
        stolen_meanwhile,
    )
    assert used["cpu_seconds"] <= used["machine_cpu_seconds"], used
    assert used["energy_by"] in ("none", "package", "cores"), used
    if used["energy_by"] == "none":
        assert "energy_joules" not in used and "drawn_joules" not in used, used
    else:
        assert used["energy_joules"] <= used["drawn_joules"], used
    # Its network is cut, and it used none: that is counted, and not left unsaid.
    assert used["received_bytes"] == 0 and used["sent_bytes"] == 0, used
    # What it read of its inputs is known from what was seen, a file only asked about too.
    assert step["output"]["inputs_read"]["by"] == "observer", step["output"]["inputs_read"]

with subtest("the collector wrote each thing the step did, and ended with the lease"):
    lines = lines_of("/home/asker/fixture/.provable/runs/*/observed.jsonl")
    kinds = {line["kind"] for line in lines}
    # Not a mark: one is written only when a look finds nothing waiting, and a run may be
    # busy to its end. When one is owed is tested with a source the test holds (served.rs).
    missing = {"observer", "fork", "exec", "exit", "open", "look", "observed"} - kinds
    assert not missing, missing
    assert "lost" not in kinds, [line for line in lines if line["kind"] == "lost"]
    assert lines[-1]["ended"] == "lease" and lines[-1]["lost"] == 0, lines[-1]
    opens = [line for line in lines if line["kind"] == "open"]
    # The step's script was started by its whole name, and so was the program it started.
    programs = [line["path"] for line in lines if line["kind"] == "exec"]
    print(programs)
    assert any(path.endswith("/step.sh") or path.endswith("/sh") or "/bash" in path for path in programs), programs
    assert any(path.endswith("/bin/env") or "coreutils" in path for path in programs), programs
    assert all(path.startswith("/") for path in programs), programs
    # A file asked for from the folder the step ran in is placed under that folder.
    below = [line for line in opens if line["path"].endswith("/below/absent")]
    assert below and below[0]["ok"] is False and below[0]["errno"] == 2, below
    assert below[0]["path"].startswith("/") and "resolved" not in below[0], below
    assert below[0]["as_asked"] is True, below
    # A step's own files are written under the folder provable knows the step by: the
    # folder the step ran in, by the machine's own name for it.
    folder = first(step, "directory")
    print("the step ran in", folder)
    looks = [line for line in lines if line["kind"] == "look"]
    read = [line for line in opens if line["path"] == folder + "/word.txt"]
    asked = [line for line in looks if line["path"] == folder + "/word.txt"]
    assert read and "ok" not in read[0] and "resolved" not in read[0], (read, folder)
    assert asked and "ok" not in asked[0] and "resolved" not in asked[0], (asked, folder)
    # A file asked about under a folder that is not there: the whole name asked for, as
    # asked. The kernel does not say which part was missing.
    partway = [line for line in looks if line["path"].endswith("/no_folder/deeper/file")]
    assert partway and partway[0]["ok"] is False and partway[0]["errno"] == 2, partway
    assert partway[0]["as_asked"] is True and "resolved" not in partway[0], partway
    assert partway[0]["path"] == folder + "/no_folder/deeper/file", partway
    # What the step wrote, and how.
    wrote = [line for line in opens if line["path"].endswith("/written.txt")]
    assert wrote and wrote[0]["mode"] == "w" and "ok" not in wrote[0], wrote
    # Every open the step's own programs made has a whole path. What is not whole is of
    # the program that confines the step, while it makes the step's mounts: it opens files
    # of /proc through a folder it held from before it had mounts of its own, and a path
    # among another's mounts is not said to be one here.
    runs = {}
    unplaced = []
    for line in lines:
        if line["kind"] == "fork":
            runs[line["pid"]] = runs.get(line["ppid"], "")
        elif line["kind"] == "exec":
            runs[line["pid"]] = line["path"]
        elif line["kind"] in ("open", "look") and line.get("resolved") is False:
            unplaced.append((runs.get(line["pid"], ""), line["kind"], line["path"], line["why"]))
    print(sorted(set(unplaced)))
    assert all(
        program.endswith("/bwrap") and why == "other_mounts" for program, kind, path, why in unplaced
    ), unplaced
    assert any(path.startswith("/proc/") for program, kind, path, why in unplaced), unplaced

with subtest("a recheck behind a run is watched, though nobody asked for that"):
    said = machine.succeed("su - asker -c 'cd fixture && provable prove --then-recheck 2>&1'")
    assert "recheck: started behind this run" in said, said
    behind = "/home/asker/fixture/.provable/recheck.log"
    machine.wait_until_succeeds(f"grep '^provable prove --recheck: ' {behind}", timeout=120)
    rechecked = machine.succeed(f"cat {behind}")
    assert "provable prove --recheck: 1 passes ran again" in rechecked, rechecked
    run = rechecked.strip().splitlines()[-1].split("runs: ")[1].split()[0]
    step = json.loads(machine.succeed(f"cat /home/asker/fixture/.provable/runs/{run}/steps/*_step.json"))
    assert step["output"]["observed"].get("observer") == "provable-collector", step["output"]["observed"]


def activity():
    """How busy the machine was during the step that mostly waits, by its newest run."""
    run = machine.succeed("ls /home/asker/idle/.provable/runs | sort | tail -n 1").strip()
    step = json.loads(machine.succeed(f"cat /home/asker/idle/.provable/runs/{run}/steps/*_idle.json"))
    print(json.dumps(step["output"].get("machine_activity")), step["output"]["observed"]["used"])
    return step["output"]["machine_activity"]


with subtest("a step that waits says how busy the machine was meanwhile, and who with"):
    machine.succeed("su - asker -c 'cp -rL /etc/observed_idle idle && chmod -R u+w idle'")
    machine.succeed("su - asker -c 'cd idle && provable prove --observe 2>&1'")
    alone = activity()
    # A load of a known size that is none of the run's: one loop, which holds one of the
    # machine's two processors while the same step runs again.
    machine.succeed("systemd-run --unit=known-load /bin/sh -c 'while :; do :; done'")
    stolen_before = stolen()
    machine.succeed("su - asker -c 'cd idle && provable prove --recheck --observe 2>&1'")
    stolen_meanwhile = stolen() - stolen_before
    machine.succeed("systemctl stop known-load")
    loaded = activity()
    for seen in (alone, loaded):
        # The six seconds of waiting are covered, but for the counts at either end that
        # hold part of what came before or after the step.
        assert 4 <= seen["covered_seconds"] <= seen["step_seconds"], seen
        assert seen["step_seconds"] >= 6, seen
        # The step itself hardly ran, and nor did the rest of its run.
        assert seen["cpu_seconds"]["step"] + seen["cpu_seconds"]["rest_of_run"] < 0.5 * seen["covered_seconds"], seen
    # The loop ran for as long as is covered, less what was stolen from this machine, and
    # without it there was much less.
    covered = loaded["covered_seconds"]
    outside = loaded["cpu_seconds"]["outside_run"]
    assert 0.8 * covered - stolen_meanwhile <= outside <= 1.6 * covered, (loaded, stolen_meanwhile)
    assert alone["cpu_seconds"]["outside_run"] / alone["covered_seconds"] < 0.5 * outside / covered, (alone, loaded)

with subtest("nothing is followed once the run is over"):
    machine.succeed("systemctl is-active provable-collector")
    assert attached() == without, (attached(), without)

with subtest("a run on a machine whose collector is stopped goes on, and says so"):
    machine.succeed("systemctl stop provable-collector")
    said = machine.succeed("su - asker -c 'cd fixture && provable prove --recheck --observe 2>&1'")
    assert "not observed: the machine's collector: it cannot watch" in said, said
