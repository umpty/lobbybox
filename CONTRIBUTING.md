# Contributing

This project follows the [umpty handbook](https://github.com/umpty/handbook). Read `process.md` there before the first change.

```sh
make check
```

runs the lint, tests and audit of CI. `make fmt` formats. A change is ready when `make check` passes.

## Requirements

- Rust through [rustup](https://rustup.rs); the toolchain is pinned in `rust-toolchain.toml`
- make
- `make setup` installs the remaining tools
- Docker, to build `client/lobby.js` (`make client`) and to run the browser tests in `e2e/`, which need Playwright 1.65.2 with its browsers

## Deviations

- **No Windows build.** The program uses permissions and file modes of Unix for its database and its key, and nothing was tested elsewhere.
- **The browser library is plain TypeScript.** `client/src/lobby.ts` is compiled by `tsc` into `client/lobby.js`, which is committed because the program embeds it. `make client` rebuilds it in a container and overwrites the committed file; `make client-check` fails when they differ, and the `browsers` job of CI runs it. biome and knip are not used for this one file.
- **A score is not sent with an idempotency key.** The rule that refuses the same value from the same name within a few minutes does the work, and answers 409.
- **Lists of scores are paged by a number, not a cursor that hides it.** A page is at most 100 long and the number is at most 10,000.
- **`examples/load.rs` is the load program**, not a benchmark of `criterion`. It prints what it measured and does not fail.
- **The browser tests are not in `make check`.** They need three browsers, so they have a job of their own, `browsers`, which `gate` waits for. That is why `.github/workflows/ci.yml` is listed in `.github/unmanaged`. `make e2e` runs them in a container.
- **Fuzzing** has targets in `fuzz/` (the parser of messages, the link check, the relay of a message), run for three minutes each by the weekly schedule of CI and by hand with `cargo +nightly fuzz run <target>` in `fuzz/`.
- **The secret of a place is kept in session storage** by the browser library, so that a reload takes the place back. The handbook forbids session tokens in storage; the secret is the key of one place in one room, it lives as long as the tab, and it was decided that a reload must not cost a player the place.
- **The compose file of the README is tried in CI.** The job `compose` builds the image, starts that file and opens connections from two forwarded addresses. `scripts/compose-check.sh <static binary>` does the same by hand.
