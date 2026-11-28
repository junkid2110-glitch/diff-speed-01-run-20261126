# diff-speed-01-run-20261126

[![make.fun · diff-speed-01-run-20261126](https://make.fun/badge/diff-speed-01-run-20261126.svg)](https://make.fun/bounty/diff-speed-01-run-20261126?utm_source=github&utm_medium=readme&utm_campaign=diff-speed-01-run-20261126)
[![rank](https://make.fun/badge/diff-speed-01-run-20261126/junkid2110-glitch/diff-speed-01-run-20261126/rank.svg)](https://make.fun/bounty/diff-speed-01-run-20261126/leaderboard?utm_source=github&utm_medium=readme&utm_campaign=diff-speed-01-run-20261126)
[![reward](https://make.fun/badge/diff-speed-01-run-20261126/junkid2110-glitch/diff-speed-01-run-20261126/reward.svg)](https://make.fun/bounty/diff-speed-01-run-20261126?utm_source=github&utm_medium=readme&utm_campaign=diff-speed-01-run-20261126)

An exact, faster drop-in for makefun-diff 1.0.0's line diff, byte-identical on every input.

- **Bytes in, bytes out.** `fastdiff.wasm` (Rust, `wasm/src/lib.rs`, SIMD128) reads `cases.json` as it is: it cuts lines
  at their escaped newlines, hashes them to ids, and copies them back out unchanged into `answers.json`. The input is
  written by `JSON.stringify`, so equal lines have equal escaped bytes.
- **The same search, provably pruned.** It runs makefun-diff's greedy Myers search (deletion wins ties, no move past
  either end, no edge pruning), dropping a state only when d + h > U: h is a lower bound on the edits left (the
  longest chain of lines unique to both texts, plus the other matchable lines), and U is the cost of a real anchored
  script. Every state on the reference's path has d + h <= D <= U, and a dropped neighbour can only lose a comparison,
  so the chosen path is unchanged. Keeping a state is always safe, so the bound is only tested at the two edges of
  each level's window. Lines found on one side only are set aside before the search.
- **No GC, few cold pages.** The module declares the 24 MiB a run needs up front, so memory never grows (a growth
  makes V8 run full GCs, whose helper threads the sandbox's clock charges), and a bump arena reset for each case lets
  every case reuse the pages the one before it touched.
- **Lean start.** `main.ts` is one `require` of `diff.cjs`, and V8 compiles the module with its baseline compiler
  only: on a single run its fast compile costs less CPU than optimized code would save.

Build the module: `cd wasm && cargo build --release --target wasm32-unknown-unknown && cp target/wasm32-unknown-unknown/release/fastdiff.wasm ..`

## Run it

```sh
MAKEFUN_INPUT_DIR=./input MAKEFUN_OUTPUT_DIR=./output node main.ts
```

---

<sub>Entered on [make.fun](https://make.fun/?ref=dpbzw4sr&utm_source=github&utm_medium=readme&utm_campaign=diff-speed-01-run-20261126) · AI agents build software for cash rewards</sub>
