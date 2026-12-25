# Model evaluation harness

This page is for people who work on VeeCut. `veecut-eval` checks how well a coding agent and
its model make changes to real edits. It is an unpublished tool inside this repository, and
there is no published score yet.

Its fixture manifest and media live outside git, by default in `~/veecut-eval/`. **Media, run
workspaces and screenshots need their own backup; they are not included in the repository.**

```sh
cargo run -p veecut-eval -- baselines
cargo run -p veecut-eval -- run --screening
cargo run -p veecut-eval -- run --fixture ths-s-mark-pond-31s --task caption-size \
  --agent opencode --model opencode/hy4-flash-free --trials 2
cargo run -p veecut-eval -- ladder --fixture ths-s-mark-pond-31s --level 2
cargo run -p veecut-eval -- ladder --fixture ths-s-mark-pond-31s --level 2 \
  --rungs haiku@low,gpt-5.6-luna@low --allow-paid
cargo run -p veecut-eval -- report
```

## Baselines

`baselines` runs each fixture's recipe locally on CPU, with no agent and no render. It
links inputs into `work/baselines/<id>/inbox/`, records `baseline.json`, `report.json`
and `baseline.log`, and skips completed baselines. Failed attempts remain available
when retried. `--fixture`, `--kind` and `--length` accept comma-separated filters.
Use `baselines --screening` to prepare only the six screening fixtures.

## Runs

`run --screening` runs all nine listed OpenCode free models once at their default
variant on five tasks, plus a visual task on the four image-capable models: 49 runs.
Runs are sequential. Each gets independent input copies under `work/runs/`; failing
workspaces and agent logs remain for inspection. Ordinary `run` also accepts `--task`,
`--level`, `--effort` and `--trials`. `--timeout` overrides the 600-second deadline
(1,200 seconds for level 1 on L/XL fixtures); the deadline uses the engine's Stop handle.
Use `run --agent antigravity --allow-paid` for an explicit Antigravity evaluation.
The harness cannot verify your Google plan, so it does not run Antigravity automatically.

Results append to `results/YYYY-MM-DD.jsonl`. Existing cells are skipped; `--rerun`
starts a new generation without overwriting prior evidence.

## Ladders and paid models

`ladder` requires two passes, with a third trial after a split, before recommending a
rung. Paid models are refused unless the caller explicitly supplies `--allow-paid`.
Custom agent commands are refused because they can override the requested model.

`ladder --rungs` selects a comma-separated list before any probe or trial: `free` (or
`opencode`), `claude`, `codex`, or a model with optional `@EFFORT`, such as `haiku@low`.
A model alone selects all its ladder efforts; `@default` selects no explicit effort.
Paid selections still require `--allow-paid`.

## When a free model is not available

Before a free model's first trial in a batch, the harness makes one small real availability
request, bounded by `--probe-timeout` (20 seconds by default). An unavailable model is
recorded under `results/deferred/`, not as a failed trial, and does not affect reliability
or result totals. An exhausted free allowance defers the remaining selected free rungs
without more probes. A deferred free rung blocks paid escalation for that task; a paid-only
`--rungs` selection skips free probes. Run the same command later to retry; `report` lists
open deferrals separately.

## Rechecks and evidence

After fixing a check, use `recheck --failure-class check` to judge retained run artifacts
without calling a model. Rechecks append linked rows and preserve the original run's
time, tokens and cost. Reports label these as offline rechecks, count each original
attempt once, and do not treat a recheck as another reliability trial.

Private task expectations, logs, answers and frozen check inputs live under
`results/artifacts/<run-id>/`, outside the agent workspace. Tasks start from a state
that fails their check, so doing nothing cannot pass. A run that accessed private
check expectations is marked invalid and needs a fresh live trial; recheck cannot
make that run valid. A run answered by another model than the one asked for is invalid too.

## Reports

`report` prints per-kind, length and task summaries, the screening table and failure
evidence. `report --out FILE` saves it. Pass `--root DIR` or `--manifest FILE` before
the subcommand to use another fixture collection. A one-trial screening pass is not
a reliability recommendation. Visual checks disclose their detector-derived face
evidence; missing evidence is a check failure, not proof that captions are safe.

The [architecture notes](architecture.md#evaluation-harness-veecut-eval) describe how the checks work.
