# Nested input conversion observations, 4 December 2026

Implementation source: `69ac583a694b37d355c6ba3e1b3ee24075eb3d12`. Baseline lowering:
`660be2b93f88b12b2d62b11e4b8ed3e62c904093`. The exact source and core hashes,
locked emitter dependencies, all 99 cells and every raw round are retained in
[results.json](results.json) and [the reproduction driver](README.md).

Environment: macOS-26.5.2-arm64-arm-64bit, Node v26.1.0. Five process pairs;
each variant executes in its own fresh process and process order alternates.
Seven rounds per process. Active unrelated workers were not paused. These are
shared-machine observations of designed fixtures, not population estimates.

| F64 fields | Operation | Rows | Baseline µs | Candidate µs | Median paired speedup |
| --- | --- | --- | --- | --- | --- |
| 8 | scanned | 2048 | 452.8750 | 380.7708 | 1.250× |
| 32 | direct | 1 | 0.4944 | 0.1695 | 2.619× |
| 32 | inner | 1 | 6.3039 | 1.2137 | 5.268× |
| 32 | whole | 1 | 1.2757 | 1.2697 | 1.004× |
| 32 | flat | 1 | 0.0431 | 0.0435 | 0.993× |
| 32 | scanned | 2048 | 1088.5208 | 364.6237 | 2.828× |
| 32 | projected | 2048 | 1085.4115 | 382.2474 | 2.747× |

The time columns are medians of process medians. The speedup is the median of
paired process ratios, so it need not equal the ratio of the displayed times.
The large nested observations consistently improve. Binary-codec calls mostly
remain near baseline because their checked decoder is a different execution
boundary. Small and mixed-module controls vary substantially across processes;
the flat 32-field median is 0.993×, with individual pairs as low as 0.504×. Earlier
acquisitions showed larger median losses on the same tiny flat control. These
adverse observations are not evidence of zero regression. Standalone flat,
whole-value and already native F32 controls retain byte-identical emitted programs.
No whole-game, browser-frame, memory-peak or universal speed claim follows.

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
