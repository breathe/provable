# Security

This says what provable holds a check to, what its records prove and to whom, and what
neither does. [docs/design.md](docs/design.md) holds the reasoning. A test holds the three
lists of record values below (`output.confined`, `output.network`, `output.reads`) to the
ones the code writes; the rest is prose, true when it was written.

## Reporting a vulnerability

Report it privately to the repository's maintainers, through its hosting service's private
vulnerability report, and not in a public issue. Say which commit you used, on which
system, and how to reproduce it. There is no bounty, and no promised response time.

## What provable runs

`provable prove`, `run`, `admit` and `take` execute the commands a flake declares, and
evaluating a flake runs its Nix code. Running provable on a flake is running that
repository's code as you. Check only what you would build.

## What a check is held to

A check's command is given an empty environment (or its declared shell's), a scratch
folder as its home folder, and a copy of its inputs. On top of that provable confines it,
by a sandbox profile on macOS and by namespaces on Linux:

| | macOS | Linux |
|---|---|---|
| Writes | Only its scratch and kept folders. | Only those; the rest of what it sees is read-only. |
| Signals | None to a process outside the sandbox. | It is alone in a process namespace. |
| Network, unless the check declares it | Every address but the machine's loopback is denied. | A network of its own, with a loopback that is its alone. |
| The home folder of whoever runs provable | Nothing in it is there, to read or to start, but for the check's own folders. | Is not there. |
| A folder above one of the check's own | No file in it is there, nor anything whose name begins with a dot. Names can be listed. | Holds nothing else. |
| The rest of the machine | Can be read. | Is not there, but for the Nix store, the system's programs and libraries, and the few files of `/etc` that say who the user is, what the loopback is called and how Nix is set. |

This is a guard against a check that depends on the machine by accident. It is not a
boundary against a hostile check:

- **On macOS other reads are not confined**: the system's files, other users' folders, and
  what others keep in folders of the machine's temporary ones.
- **On macOS the loopback is the machine's**, so a check reaches any service that listens
  there.
- **What a check declares opens more on Linux**: a network shows it how the machine looks up
  a name and whom it trusts; a graphics processor shows it the drivers and `/sys`.
- **A host check** (`host = true` in the flake) is not confined at all. Only a check that
  says so gets this.
- **Confinement cannot always be applied.** Inside a sandbox that forbids another, the
  check runs under that one. A provable built without the means confines nothing.

Each step's record, and the pass made from it, says what applied: `output.confined` is
`provable`, `inherited` or `none`; `output.network` is `cut`, `declared` or `open`;
`output.reads` is `named`, `home_hidden` or `open`. A flake that says `provable.requireConfined`
has its checks run only under provable's own confinement, and a target that says
`requireConfined` takes only passes made there.

## What was seen, apart from what was allowed

Two things record what a check did, and neither refuses anything:

- **Marked data.** A marker planted in a file a check should never read is looked for in
  what each step leaves (its log, its events, its outputs), and a finding is in the step's
  record and its pass.
- **An observer.** A run that is watched (`prove --observe`, or `--observer PROGRAM`)
  records, for each step, the files its processes opened outside its own folders and the
  Nix store. The run proves the observer before it believes it, and a step says how
  complete the observation was. On macOS the observer is a program outside provable, about
  one open in five cannot be placed, and events can be lost on a busy machine.

On Linux the observer is provable's collector, a service a machine turns on
(`nixosModules.collector`). It is not root: it runs as a user of its own with `CAP_BPF` and
`CAP_PERFMON`, which let it read anything the kernel holds and change nothing. Whoever is
let ask it can have a process of their own watched, and no other user's.

## What a pass and an admission prove

A pass is stored under a key that covers what the check was given. A gate reads passes and
the binary cache and runs nothing.

- **On one machine**, a pass is a file under `.provable/`. Whoever can write there can
  write one. It is evidence for those who share the machine, not proof against someone who
  controls it.
- **Between machines**, a pass or a run of a pass again is taken only when signed by a
  key the target pins (`passKeys`), a post-quantum key the machine's hardware holds.
- **A channel's move** is a Git commit signed by a key the target pins and, where one is
  pinned, co-signed by a post-quantum key. A machine that follows a channel requires the
  keys its own configuration names, and follows forward only.
- **A build** is installed from a binary cache only when signed by a build key the
  machine's Nix trusts.

Each key says one thing and is useless for the others. The design's table, "Who is trusted
with what, across machines", says what an attacker can do with each alone.

## Keys and credentials

- provable reads no ambient credentials: not a cloud provider's files in the home folder,
  not inherited variables. A credential is an authority with a name, and a machine's routes
  file says how the machine has it.
- A key the hardware holds signs without leaving it, and its handle is useless on another
  machine. Such a key does not yet ask for its holder's presence at each signature, so a
  process in the holder's account can use it.
- No token or key is written to a record or a log.
- Not built: authorities minted for a short time, the broker, and the audit's events.

## The files for coding agents

`AGENTS.md` and `.claude/settings.json` are read by coding agents working in this
repository. The settings let a sandboxed session use Nix and Cargo and load the flake's
development shell before each command.
