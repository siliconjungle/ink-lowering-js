# Nested input conversion observations, 4 December 2026

Implementation source: `cc4b3dcab5d8307bc86f21bda0916e279dddc3cc`. Baseline lowering:
`660be2b93f88b12b2d62b11e4b8ed3e62c904093`. The exact source and core hashes,
locked emitter dependencies, all 99 cells and every raw round are retained in
[results.json](results.json) and [the reproduction driver](README.md).

Environment: macOS-26.5.2-arm64-arm-64bit, Node v26.1.0. Five process pairs;
each variant executes in its own fresh process and process order alternates.
Seven rounds per process. Active unrelated workers were not paused. These are
shared-machine observations of designed fixtures, not population estimates.

| F64 fields | Operation | Rows | Baseline µs | Candidate µs | Median paired speedup |
| --- | --- | --- | --- | --- | --- |
| 8 | scanned | 2048 | 370.4049 | 308.9974 | 1.205× |
| 32 | direct | 1 | 0.4169 | 0.1565 | 2.908× |
| 32 | scanned | 2048 | 904.5572 | 321.5912 | 2.862× |
| 32 | projected | 2048 | 911.5051 | 335.5456 | 2.753× |
| 32 | inner | 1 | 5.1802 | 0.9936 | 5.479× |
| 32 | whole | 1 | 0.9886 | 1.0904 | 0.980× |
| 32 | flat | 1 | 0.0267 | 0.0358 | 0.727× |

The time columns are medians of process medians. The speedup is the median of
paired process ratios, so it need not equal the ratio of the displayed times.
The large nested observations consistently improve. Binary-codec calls mostly
remain near baseline because their checked decoder is a different execution
boundary. Small/whole-value and mixed-module flat controls retain losses; the
flat 32-field module's roughly 27 ns baseline versus 36 ns candidate is a material
relative microbenchmark regression. Standalone flat, whole-value and already
native F32 controls retain byte-identical emitted programs. No zero-regression,
whole-game, browser-frame, memory-peak or universal speed claim follows.

At width 32, plain generated JavaScript is smaller, while gzip/Brotli sizes are
slightly larger. This is a conversion-work improvement, not a general executable
compression result. Import observations are retained separately from calls and
are not network/browser cold starts.

Correctness checks cover complete reference results and metadata, raw F64 bits,
observed getter snapshots, aliases, strict unused source reads, preconditions,
fresh host mutation, detached outputs and the established stateful fallback.
The full core and JavaScript suites passed during development; the final pin and
focused alias/conversion/native-F32 tests pass against the published core package.
Standalone Rust's 26 tests pass; Wasm builds with the same core/Rust graph but has
no standalone execution tests. Final distribution/device acceptance belongs to
its coherent package integration CI, not these timing observations.
