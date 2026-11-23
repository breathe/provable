# provable

Provable builds, tests and deploys with Nix: every result carries its evidence.

- Every step leaves a typed record with one state and, when it fails, the original error.
- A check's pass is stored under a key that covers everything it read, so a pass stands in
  for running it again, and a miss says what changed.
- Main moves only to a tested commit; a deployment moves only to what was built and
  qualified before it.
- Every credential is named, minted through one declared route, and audited at each use.

Early work. [docs/design.md](docs/design.md) is the target; its crate table says what exists.

## Development

```bash
nix develop
cargo nextest run
```
