# Time to explain

How long it takes to go from "it failed" to "I can say why", using only what provable recorded.
provable exists so that every result can be explained from its evidence, so this time is a
measure of the tool itself, not only of whoever reads its output. This page collects real
cases and the strategies they support, and the code is written to them.

## How to add a case

Add a case whenever a failure, real or drilled, took more than a minute to explain, or was
explained at once because of something worth repeating. One row: what failed, how long it
took to explain (measured, not guessed), what made it slow or fast, and what changed. Then
cite a strategy, or, when two cases point the same way, write a new one. A strategy with no
case behind it does not belong here. When the system enforces a strategy, so that it can no
longer be got wrong, say how and keep it as a record of why.

## Cases

| # | Date | What failed | Time to explain | Why that long | What changed |
|---|---|---|---|---|---|
| 1 | 2026-11-23 | The first Linux run of `provable check`: `compile` failed in 2.5 s | about 2 minutes | The step's cause gave the log's last lines (`linking with cc failed`), but the reason, `NIX_BUILD_TOP: unbound variable` in the compiler wrapper, was only in the full log, which the run kept as an artifact | A shell's checks get `NIX_BUILD_TOP` (S2, S6) |
| 2 | 2026-11-23 | The second Linux run: `impure path … used in link` | about 3 minutes | The log named the variable's effect, not the variable; finding `NIX_ENFORCE_PURITY` meant knowing what `nix develop` drops, then checking it against the `nix` binary | provable drops what `nix develop` drops (S5, S6) |
| 3 | 2026-11-24 | `provable gate main` on provable itself: "no target named main … the flake declares []" | about 2 minutes | The refusal printed what it saw (`[]`) at which commit, which was enough to suspect the lookup, not the flake; `<flake>#provable` had found the package named `provable` | Targets are read from the attribute itself; the fixture has such a package (S3, S6) |
| 4 | 2026-11-24 | A build test on Linux: "record runs/…/steps/01_app.json already exists with other bytes" | under a minute | The message named the record and the create-only rule, which pointed straight at two runs sharing an id | Run ids are unique within a process (S2) |
| 5 | 2026-11-24 | Two escape tests on Linux: "8105 left the group and is not followed, so it still runs" | under a minute | The assertion stated the expectation it checked, so the false premise (the shell's job control had not moved the job) was plain | The tests leave the group themselves (S2) |
| 6 | 2026-11-23 | macOS process following saw no events | about 5 minutes | Nothing recorded how many events arrived; a temporary print showed 0 events and registrations that succeeded, which pointed at the buffer (an empty `Vec` offers no room) | (S4) |
| 7 | 2026-11-23 | The second build evaluation failed: "opening file …-source: No such file or directory" | about 10 minutes | Nix reads a Git source in place without copying it to the store; the error named a path but not that it was never made, and four probes were needed | The source is prefetched once; Nix behaviour is probed in isolation before code relies on it (S4, S6) |
| 8 | 2026-11-24 | `provable gate main` refused a commit made after the last check | seconds | The refusal named the check, said it had no pass at that commit, and listed the file that changed since its last pass | (S3) |
| 9 | 2026-11-24 | `provable check` after the tests' fixtures took nixpkgs as a locked GitHub revision: three real-Nix tests failed, "Could not resolve host: github.com" | about a minute | The screen showed only `error: test run failed`; the log showed Nix fetching nixpkgs. Under plain `cargo nextest` the change had measured 10.6 s down to 3.6 s, because Nix found the revision in the caller's fetcher cache; a check runs with its own `HOME`, which has none | Reverted; the faster fixture depended on the caller's state, which a check excludes (S2, S4) |
| 10 | 2026-11-24 | After an unmade shell root became a failure, two fake shell tests failed: "the shell of unit could not be held from garbage collection under /nonexistent/provable-cache/roots/…" | under a minute | The cause named the folder; the tests' shared cache helper pointed at a folder that cannot exist, so every fake shell test had read its shell unrooted for as long as the fallback existed, and nothing said so | Shell tests get a writable cache folder; an unmade root fails the step (S7) |
| 11 | 2026-11-26 | The first run of provable's own `tests` under the sandbox that confines a check's writes: two real-Nix tests failed, "creating temporary file '/tmp/nix-anonymous.…': Operation not permitted" | under a minute | The denied write named its path, in the step's log. Nix on macOS leaves a `TMPDIR` under `/var/folders/` for `/tmp`, so those tests had always written outside their check's folders and nothing had said so | The scratch folder's path is resolved (`/private/var/folders/…`), which Nix keeps to (S2, S6) |
| 12 | 2026-11-27 | `a_daemon_that_calls_setsid_is_followed_and_stopped` failed twice in about eight runs: "strays: false, outside: []" | about 3 minutes | The assertion printed the whole supervision, which showed the daemon was never seen; `follow_macos` names that race (a process that forks and exits before it is watched), and the test's starters exited at once, so it held only when the supervisor won | The starters stay 0.3 s after their fork, as the test's own description said (S2) |
| 13 | 2026-12-02 | The first `provable build` against an S3-compatible object store: the entry `Failed` in 0.1 s, "the binary cache … could not be asked" (`cache_unreadable`), with a good credential | under a minute, by another session reading the step record | The record held the whole `nix` call (what was removed from its environment, the one credentials file, every argument) and Nix's own words, "error: path … is not valid", so it was plain that the cache had been asked and had answered "I lack it" by failing, where a folder answers `null` and succeeds. Nothing had to be run again to see it | `cache_missing` reads that failure as lacking and asks each path alone; the gate's reason for a lacking path names the authority, since a store that refuses a key says the same words |
| 14 | 2026-12-03 | In a long agent session every command stopped starting, first the sandboxed ones: the command line was past the operating system's limit | under a minute once asked why, after several minutes of commands failing with no cause given | Nothing of provable's failed, so nothing was recorded; the cause was in a file of the harness's, which held about a dozen copies of the shell's variables (1,485 lines against 60). The session hook appended `provable shell-env`'s output and was assumed to run once a session; it runs again after each compaction, and nobody had counted | The hook writes one line, `provable shell-env --deferred`, replacing what was there; the shell is loaded by each command, in 13 ms while the project's files are the same (S4) |
| 15 | 2026-12-03 | The first channel with a source, read back from its remote: an offer evaluated, and any output read from the admitted source failed, "repository 'https://…?narHash=sha256-…' not found" | under a minute | Nix's error quoted the address it had asked Git for, with the hash still in it: for an `https` remote Nix sends an address's other parameters on to the server, where for a folder it takes them itself. The generated flake had been probed and tested against repositories in folders only, which is where its tests can run | The source is fetched by its commit and its hash checked afterwards, so no address carries a hash; a test holds that another source is refused. The remote kind itself is not in a test: provable has no `https` Git server to stand in for one (S4) |
| 16 | 2026-12-03 | A Mac stopped following every channel: an admitted commit moved a channel and nothing happened | about 3 minutes | Nothing had failed that could record it: the follower was not running. Its log ended in the middle of an activation ("Activating namedLaunchAgents") with no "done", its state named the configuration before, and `launchctl list` did not have its agent. The switch had changed the follower's own agent (a watch path for a channel just added); loading an agent anew stops every process of its group, the activation among them, before the agent was started again. A probe with two throwaway agents showed a process in a group of its own is not stopped | The follower runs its switch in a process group of its own, which records the switch itself; a test stops a follower in the middle of one. A follower that is not running still says nothing: what would notice is whatever waits on it (`provable deploy wait`), which times out (S1, S4) |
| 17 | 2026-12-03 | A second machine's first read from a vault: "answered 400: invalid_grant, Error connecting to the given credential's issuer", from a provider whose issuer is never reached | a few minutes, by another session that knew the provider had not been given that machine's key yet | The refusal kept the service's answer, word for word, and the answer was misleading: a provider given its keys directly says it could not reach the issuer when a token's key is not among them, which reads as a fault of the network. The refusal also called the file that says where a secret is "the key file" | The refusal says what that answer means for such a provider, and what to give it; it names what a route keeps as that, whatever its form (S2, S3) |
| 18 | 2026-12-03 | Two tests failed for anyone who ran `cargo nextest run` in a plain terminal, and passed under `provable check` and in an agent's sandbox | about 5 minutes, once it was noticed; nobody had noticed, since every run that was looked at was inside a sandbox | The tests' commands wrote a marker file beside the test's own files, which a check may not do: it may write in its scratch folder and its slot. provable's confinement refused the write only where provable could apply it; inside another sandbox it cannot (`output.confined` is `inherited`), so there the write went through and the tests passed | The commands say what they have to say on their own output, which is the check's log, as a real check must; all tests pass in a plain terminal. What would have caught it sooner is running the tests once where provable confines them itself, which nothing does unattended (S4, S6) |
| 19 | 2026-12-04 | The first gate on a second machine admitted the commit, as hoped, and also moved the channel again for the commit it already named | at once | The gate's own line said it ("now names this commit", where "already names" was expected), and the two records differed in one field, the source's URL: `https` as one machine names the remote, `ssh` as the other does. A channel had counted as naming a commit only when the gating machine's own key had signed that exact record, which was written when one machine gated | A channel names a commit when keys the target pins signed the same target, commit and offers, whatever each machine wrote of where things are fetched from; a test gates one commit from two machines. Both followers had taken the second record, signed by a pinned key, and were unharmed (S2) |
| 20 | 2026-12-04 | After a Linux machine's follower switched to the configuration that gave it a socket to be started by, nothing listened for hints, and nothing would have until someone looked | at once, by the session that looked | The service manager's journal said it in one line: "Socket service provable-follow.service already active, refusing". A socket is not started while the unit it starts runs, and the switch that brought the socket was made by that unit. The module had been evaluated in a test and tried on a Mac, where launchd has no such rule; it had not been run under systemd before it was admitted | Each run of the unit ends by starting its socket. What would have caught it is the module run once on a machine of each kind before admission, which nothing here can do for the other kind: the report from that machine was the test (S4) |
| 21 | 2026-12-05 | A sandbox profile written to cut a check's network, keeping loopback, let a fetch from an outside address through: it answered `301` in 19 ms where a refusal was expected | about 2 minutes | Nothing recorded it: it was a probe, before any code. The first probe had fetched by name, which failed (name resolution was cut) and looked like success of the profile; only a fetch by address showed the hole. One rule at a time then found it: a rule allowing every network operation for a local loopback address also allows every outbound connection, whose local end is not yet bound. Variables of the session that named a local proxy were ruled out first, by an empty environment | The profile allows each operation by name (bind, inbound to loopback, outbound to loopback), and a test holds its text and that no rule gives the whole network to a local address. A real check is tested against a socket outside its folders, not against the internet, which a test cannot depend on; so the hole itself, an outside address, is held by the profile's text and not by a run (S4) |
| 22 | 2026-12-05 | After the pass schema went from v8 to v9, every check failed in 0.1 s without running: "the stored passes of clippy cannot be read: record schema is provable.pass.v8, expected provable.pass.v9" | at once | The summary named the record's schema and the one expected. The rule that a pass of an earlier schema is neither reused nor compared with had its number written in it ("below 8"), so the first bump after it was written made every earlier pass an error. The test of that rule rewrote a record to v7, which the written number still covered | The rule takes its number from the schema provable writes, and the test rewrites a record to the version before the current one. It was found before admission only because provable checks itself with the binary being changed (S2, S4) |

## Strategies

**S1. Every declared step leaves a record, whatever happened.** Passed, failed, reused, not
started, uncertain. A check after an interrupt is still listed, as `NotStarted`. A step that
did nothing says so and is not reported as passed.

**S2. A failure records its cause, not only its place.** The failing command's last lines, the
record that already existed, the expectation an assertion checked. If explaining it needs
the full log, the record is incomplete; and the log is kept where it can be read after the
machine is gone (the CI run's artifact). (Cases 1, 4, 5, 9, 19.)

**S3. A refusal says what is wrong, what it saw, and what to do.** The gate says which
requirement is not met and why, at which commit, and which files changed; an option error
names the flag or variable that would supply what is missing. (Cases 3, 8.)

**S4. Say whether a claim was measured or read, and measure before building on it.** An
explanation from reading code is a guess until it is measured. Count what arrives (events,
paths, bytes) rather than assume it; probe the tool's behaviour in isolation before code
depends on it; and measure where the claim will hold (under `provable check`, not only
under the bare tool), since the caller's caches and settings are not the check's. (Cases 6,
7, 9, 14, 15, 16, 18.)

**S5. Do what the reference tool does, and say so.** Where provable stands in for a step a
person would run by hand (`nix develop`, `nix build`), it follows that tool's behaviour,
names where it differs, and why. (Case 2.)

**S6. The tests answer as the real thing does, and every real surprise is fed back into
them.** A fake that answers differently from Nix hides the failure until it is real. When
reality surprises, add the case to the fixture (a package named `provable`, a shell carrying
`NIX_ENFORCE_PURITY`), and run on every platform the tool claims. (Cases 1, 2, 3, 7.)

**S7. No silent degraded path.** When something a step relies on is missing (a root, a
cache, a network the tool reaches for), the step fails and names it, rather than carrying
on in a weaker mode. A degraded path works until it does not, and then fails later and
elsewhere, or not at all: a warning nobody reads and a test fixture nobody fixes. (Cases
9, 10.)

## Open questions

- Which strategies a test can enforce rather than a reader remember: for example, that every
  refusal names what would supply what is missing (S3), or that a failed step's cause holds
  more than a log path (S2).
- Case 1 was slower than it needed to be because the cause was past the log lines the record
  keeps. Whether the record should keep the error lines a tool marks as such (`error:`,
  `note:`) rather than only the last lines is not settled.
