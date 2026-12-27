import json

SOCKET = "/run/provable-collector/collector.sock"

machine.wait_for_unit("provable-collector.service")
machine.wait_for_file(SOCKET)

with subtest("the kernel takes the programs from a daemon with two capabilities and no more"):
    print(machine.succeed("journalctl -u provable-collector --no-pager"))
    machine.succeed("journalctl -u provable-collector --no-pager | grep -F 'the kernel took the programs'")
    pid = machine.succeed("systemctl show -p MainPID --value provable-collector").strip()
    status = machine.succeed(f"cat /proc/{pid}/status")
    held = {line.split(":")[0]: line.split(":")[1].strip() for line in status.splitlines() if ":" in line}
    # CAP_PERFMON is 38 and CAP_BPF 39.
    assert int(held["CapEff"], 16) == (1 << 38) | (1 << 39), held["CapEff"]
    assert int(held["CapBnd"], 16) == (1 << 38) | (1 << 39), held["CapBnd"]
    assert held["Uid"].split()[0] != "0", held["Uid"]


def complained():
    """What the collector's log says it could not do, or lost."""
    log = machine.succeed("journalctl -u provable-collector --no-pager -o cat")
    return [line for line in log.splitlines() if "could not" in line or "lost" in line]


def attached():
    """The tracing programs attached in the kernel now, whoever attached them."""
    links = json.loads(machine.succeed("bpftool -j link show"))
    return [link for link in links if link.get("type") in ("tracing", "raw_tracepoint")]


def lines_of(file):
    """What the collector answered, read through the folder the machine shares with the test.
    A command's output comes over the machine's console, which loses parts of a long one
    (over about 100 KB) when the host is busy."""
    name = f"answer-{len(list(machine.shared_dir.iterdir()))}.jsonl"
    machine.succeed(f"cp {file} /tmp/shared/{name}")
    return [json.loads(line) for line in (machine.shared_dir / name).read_text().splitlines()]


with subtest("nothing of the collector's runs in the kernel while no tree is followed"):
    # What the system itself attaches is there before any run, and the collector adds nothing.
    machine.succeed("systemctl stop provable-collector")
    without = attached()
    machine.succeed("systemctl start provable-collector")
    machine.wait_for_file(SOCKET)
    assert attached() == without, (attached(), without)

with subtest("a second collector does not start"):
    pid = machine.succeed("systemctl show -p MainPID --value provable-collector").strip()
    program = machine.succeed(f"readlink /proc/{pid}/exe").strip()
    said = machine.fail(f"{program} --socket {SOCKET} 2>&1")
    assert "another collector runs" in said, said
    machine.succeed("systemctl is-active provable-collector")

with subtest("one who may not ask cannot"):
    machine.succeed("su stranger -c 'collector_machine ask observe $$ /tmp/stranger.jsonl < /dev/null'")
    told = lines_of("/tmp/stranger.jsonl")
    assert len(told) == 1 and told[0]["ready"] is False and "Permission denied" in told[0]["why"], told

with subtest("one who may ask cannot have another's process followed"):
    machine.succeed("su asker -c 'collector_machine ask observe 1 /tmp/other.jsonl < /dev/null'")
    told = lines_of("/tmp/other.jsonl")
    assert len(told) == 1 and told[0]["ready"] is False and "not the asker's own" in told[0]["why"], told

with subtest("a file copied without a byte of it being read is still seen to be opened"):
    # A filesystem that can give a copy the same blocks as its source: the copy is made by
    # the kernel, and the program that asks for it reads nothing.
    machine.succeed(
        "truncate -s 256M /var/blocks && mkfs.btrfs -q /var/blocks && mkdir -p /mnt/shared"
        " && mount -o loop /var/blocks /mnt/shared && chown asker /mnt/shared"
    )
    machine.succeed(
        "su - asker -c 'cd /mnt/shared && echo data > source && "
        "(sleep 4 | collector_machine ask observe $$ /tmp/copied.jsonl &) ; "
        "until grep -q ready /tmp/copied.jsonl 2>/dev/null; do sleep 0.1; done; "
        "cp --reflink=always source cloned && cp --reflink=never source copied && "
        "until test -e /tmp/copied.jsonl.whole; do sleep 0.1; done'"
    )
    copied = lines_of("/tmp/copied.jsonl")
    sources = [line for line in copied if line["kind"] == "open" and line["path"] == "/mnt/shared/source"]
    print(sources)
    # Once by the copy that shares blocks, and once by the copy the kernel makes.
    assert len(sources) == 2 and all(line["mode"] == "r" and "ok" not in line for line in sources), sources
    assert copied[-1]["ended"] == "lease", copied[-1]
    # It says which build of it this is: the name of its store path.
    assert copied[0]["version"] in program and "provable-collector" in copied[0]["version"], copied[0]

PREEMPT = "/sys/kernel/debug/sched/preempt"
PROCESSES, EACH = 24, 2000


def crowd(mode, what):
    """What is not as it was in what is told of many processes that ask for files all at
    once, on a kernel that takes processors from them as `mode` says, asked for `what`."""
    machine.succeed(f"echo {mode} > {PREEMPT}")
    folder, out = f"/tmp/crowd/{mode}/{what}/some/depth", f"/tmp/crowd-{mode}-{what}.jsonl"
    machine.succeed(f"install -d -o asker {folder}")
    machine.succeed(
        f"su - asker -c 'cd {folder} && "
        f"(until test -e {out}.over; do sleep 0.2; done | collector_machine ask {what} $$ {out} &) ; "
        f"until grep -q ready {out} 2>/dev/null; do sleep 0.1; done; "
        f"collector_machine crowd {PROCESSES} {EACH} && touch {out}.over && "
        f"until test -e {out}.whole; do sleep 0.1; done'"
    )
    told = json.loads(machine.succeed(f"collector_machine told {out} {folder} {PROCESSES} {EACH}"))
    print(f"crowd, {mode}, {what}: {told}", complained())
    return told


with subtest("what many processes at once ask for is all seen, whoever loses a processor"):
    # The kernel can take a processor from a task in the middle of the collector's own
    # programs, and passes over them for the task that has it then. How readily it does is
    # its preemption's mode, of which a kernel has some or all.
    modes = machine.succeed(f"cat {PREEMPT}").replace("(", "").replace(")", "").split()
    found = {(mode, what): crowd(mode, what) for mode in modes for what in ("observe", "observe+usage")}
    for mode, told in found.items():
        # None is another's, none is there twice, and one that is missing was said to be.
        assert told["wrong"] == 0 and told["twice"] == 0 and told["missing"] <= told["lost"], (mode, told)
        # Hardly any is, if any: a run that lost one is no evidence of what a step opened.
        assert told["lost"] <= told["events"] / 10_000, (mode, told)
        # The programs the crowd ran, itself among them, and the processes, with the few of
        # the shell beside them.
        kinds, least = told["kinds"], told["programs"] - told["lost"]
        assert min(kinds["exec"], kinds["fork"], kinds["exit"]) >= least, (mode, told)

with subtest("a watch that asks what the tree uses is told how long it ran"):
    # A loop that holds a processor for two seconds, and a second that runs beside it for
    # one. The lease is held a little longer than both.
    machine.succeed(
        "su - asker -c '"
        "(sleep 5 | collector_machine ask observe+usage $$ /tmp/used.jsonl &) ; "
        "until grep -q ready /tmp/used.jsonl 2>/dev/null; do sleep 0.1; done; "
        "timeout 2 sh -c \"while :; do :; done\" & timeout 1 sh -c \"while :; do :; done\" ; wait; "
        "until test -e /tmp/used.jsonl.whole; do sleep 0.1; done'"
    )
    used = lines_of("/tmp/used.jsonl")
    print([line for line in used if line["kind"] in ("observer", "usage", "observed")])
    assert "usage" in used[0]["covers"], used[0]
    assert used[0]["usage"]["every_ms"] == 1000, used[0]
    lines = [line for line in used if line["kind"] == "usage"]
    # Said as it goes, not only at the end.
    assert len(lines) >= 2, lines
    # And as it happens: a loop that holds a processor is counted while it holds it. Both
    # loops ran in the first stretch, each on a processor of its own, from as soon as a
    # busy machine had started them.
    begun = [ran for _, ran in lines[0]["pids"] if ran > 250_000]
    assert len(begun) == 2 and max(begun) <= 1000 * lines[0]["over_ms"] + 100_000, lines[0]
    tree =sum(line["cpu_us"] for line in lines)
    # Three seconds of loops, and little else: the shells and the waiting cost almost nothing.
    assert 2_700_000 <= tree <= 3_700_000, tree
    for line in lines:
        # The tree's time is part of the machine's, and no more than every processor for
        # the whole stretch.
        assert line["cpu_us"] <= line["machine_cpu_us"] <= 2 * 1000 * line["over_ms"] + 100_000, line
        # The processes' times are the tree's, but for a stretch that ended as they were read.
        assert abs(sum(ran for _, ran in line["pids"]) - line["cpu_us"]) <= 20_000, line
    # Each loop is a process of its own, with its own time.
    each = {}
    for line in lines:
        for process, ran in line["pids"]:
            each[process] = each.get(process, 0) + ran
    loops = sorted(ran for ran in each.values() if ran > 500_000)
    assert len(loops) == 2 and 800_000 <= loops[0] <= 1_300_000 and 1_700_000 <= loops[1] <= 2_300_000, each
    # This machine has no counter of energy, or says how the tree's is reckoned.
    energy = used[0]["usage"]["energy"]
    assert energy in ("none", "package", "cores"), used[0]
    if energy == "none":
        assert all("energy_uj" not in line and "package_uj" not in line for line in lines), lines
    else:
        assert all(line["energy_uj"] <= line.get("cores_uj", line.get("package_uj")) for line in lines), lines
    assert used[-1]["ended"] == "lease", used[-1]

with subtest("runs are watched at once, one of them inside another, and each is told its own"):
    # Each holds a processor for a second of its own, and the inner one's is the outer's too.
    # One apart from both is watched meanwhile.
    machine.succeed("cd /tmp && echo x > of_outer && echo x > of_both && echo x > of_apart && echo x > of_after")
    watched = """
        out=$1; shift
        (until test -e $out.over; do sleep 0.1; done | collector_machine ask observe+usage $$ $out &)
        until grep -q ready $out 2>/dev/null; do sleep 0.1; done
        for each in "$@"; do eval "$each"; done
        touch $out.over; until test -e $out.whole; do sleep 0.1; done
    """
    (machine.shared_dir / "watched.sh").write_text(watched)
    loop = 'timeout 1 sh -c "while :; do :; done"'
    (machine.shared_dir / "at_once.sh").write_text(
        f"""
        sh /tmp/shared/watched.sh /tmp/apart.jsonl 'cat /tmp/of_apart' '{loop}' &
        inner() {{ sh /tmp/shared/watched.sh /tmp/inner.jsonl 'cat /tmp/of_both' '{loop}'; }}
        (
          set -- /tmp/outer.jsonl $(exec sh -c 'echo $PPID')
          (until test -e $1.over; do sleep 0.1; done | collector_machine ask observe+usage $2 $1 &)
          until grep -q ready $1 2>/dev/null; do sleep 0.1; done
          cat /tmp/of_outer; inner; cat /tmp/of_after; {loop}
          touch $1.over; until test -e $1.whole; do sleep 0.1; done
        )
        wait
        """
    )
    machine.succeed("su - asker -c 'sh /tmp/shared/at_once.sh'")
    told = {name: lines_of(f"/tmp/{name}.jsonl") for name in ("outer", "inner", "apart")}
    opened = {
        name: {line["path"] for line in lines if line["kind"] == "open" and line["path"].startswith("/tmp/of_")}
        for name, lines in told.items()
    }
    print(opened)
    assert opened == {
        "outer": {"/tmp/of_outer", "/tmp/of_both", "/tmp/of_after"},
        "inner": {"/tmp/of_both"},
        "apart": {"/tmp/of_apart"},
    }, opened
    ran = {name: sum(line["cpu_us"] for line in lines if line["kind"] == "usage") for name, lines in told.items()}
    print(ran)
    assert 1_700_000 <= ran["outer"] <= 2_500_000, ran
    assert all(800_000 <= ran[name] <= 1_400_000 for name in ("inner", "apart")), ran
    assert all(lines[-1]["ended"] == "lease" and lines[-1]["lost"] == 0 for lines in told.values()), told

with subtest("what a tree has from another machine and gives it is counted to the byte"):
    # Another network of this machine's, joined to its own by a wire: what goes to an address
    # there leaves by it, as it would to another machine.
    machine.succeed(
        "ip netns add other && ip link add here type veth peer name there netns other"
        " && ip addr add 10.99.0.1/24 dev here && ip addr add fd99::1/64 dev here nodad && ip link set here up"
        " && ip -n other addr add 10.99.0.2/24 dev there && ip -n other addr add fd99::2/64 dev there nodad"
        " && ip -n other link set there up"
        # By its whole name: a unit has not the PATH of who starts it.
        " && systemd-run --unit=moved ip netns exec other $(command -v collector_machine) serve 10.99.0.2 fd99::2"
    )
    machine.wait_until_succeeds("journalctl -u moved --no-pager | grep -w serving", timeout=60)
    said = machine.succeed(
        "su - asker -c '"
        "(sleep 6 | collector_machine ask observe+usage $$ /tmp/moved.jsonl &) ; "
        "until grep -q ready /tmp/moved.jsonl 2>/dev/null; do sleep 0.1; done; "
        "collector_machine move 10.99.0.2 fd99::2; "
        "until test -e /tmp/moved.jsonl.whole; do sleep 0.1; done'"
    )
    moved = lines_of("/tmp/moved.jsonl")
    print(said, [line for line in moved if line["kind"] in ("observer", "usage", "observed")])
    assert moved[0]["usage"]["network"] is True, moved[0]
    each = [part for line in moved if line["kind"] == "usage" for part in line.get("network", [])]
    # One process did it all, and none of what it moved over the loopback is there.
    assert len({process for process, _, _ in each}) == 1, each
    counted = [sum(received for _, received, _ in each), sum(sent for _, _, sent in each)]
    assert counted == json.loads(said), (counted, said)
    machine.succeed("systemctl stop moved")

with subtest("a watch that does not ask is told nothing of it"):
    assert "usage" not in copied[0]["covers"] and "usage" not in copied[0], copied[0]
    assert not [line for line in copied if line["kind"] == "usage"]

with subtest("the collector could do all it asked to"):
    assert not [line for line in complained() if "could not" in line], complained()

with subtest("nothing is followed once a watch is over"):
    machine.succeed("systemctl is-active provable-collector")
    assert attached() == without, (attached(), without)
