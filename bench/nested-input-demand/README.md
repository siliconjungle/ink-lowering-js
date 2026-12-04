# Nested borrowed input conversion

This experiment compares the complete public JavaScript call boundary before
and after nested field-demand conversion. It is a designed mechanism study, not
an unseen-application, whole-game, browser-frame or universal performance claim.

Baseline lowering revision: `660be2b93f88b12b2d62b11e4b8ed3e62c904093`.
The added core API is packaged at
`773d756ca6baced0afd44da0f1eb87cab1a319d6` in the Ink distribution repository.
Its `core` tree is `f7d8c4554a0981e7b88dffe0b8dadcb603b18baa`.

```sh
python3 bench/nested-input-demand/run.py \
  --core /path/to/matching/ink-lang/core \
  --output /path/to/temporary/nested-demand-results \
  --processes 5
```

The driver materialises only the baseline manifest and source. Both lowerers
link against the same core, whose existing executable meanings are unchanged.
Dependency preparation, compiler builds, source checking, emission and oracle
construction happen outside the measured calls. Untimed validation builds have
debug and incremental output disabled. No knowledge database, report store or
build target is copied into the experiment.

Each of five pairs uses separate fresh Node processes for the baseline and
candidate, reversing process order on alternate pairs. Each process runs seven rounds.
Rows report each process's median call cost and the median of its paired speedup
ratios. This avoids sharing V8 call-site feedback between variants. Sample
extrema are observations, not confidence intervals. Other active
workers are not stopped; interpret the results as shared-machine observations.

The three boundaries are deliberately distinct:

- `functions`: complete trusted target-native public calls, including the input
  representation conversion and returned result.
- `call`: the name/argument-array wrapper around the same trusted interface. It
  does not add input validation or JSON decoding.
- `binary`: checked input-byte decoding, execution and complete result encoding.
  Input encoding is client preparation outside the measured interval. Every
  returned byte is consumed and compared with independently expected result bytes.

Record widths 2, 8 and 32 exercise scalar observations, scans, list projections,
nested lists, binary64 results, complete-record outputs and flat controls.
List sizes are 1, 128 and 2048. Reference execution supplies exact initial
oracles; independent JavaScript computations check every complete timed result
before and after acquisition. Results are fully consumed within the timed calls.
Standalone flat and whole-record control programs must retain byte-identical
emission. All public logical metadata is compared, excluding only the emitted
JavaScript artifact's own digest.

Fresh-process module import observations and uncompressed/gzip-9/Brotli-5 sizes
are reported separately. Imports are not network/browser cold starts. Compressed
size and a shorter input descriptor do not establish runtime profitability.

The driver freezes its worker and emitter inputs, records source hashes and
rejects observations if compiler sources change during acquisition. Raw rounds,
every adverse cell and complete output checks are retained in `results.json`.
Generated baselines, compiler targets and emitted modules are disposable after
the source, dependency locks and required reproduction material are published.
