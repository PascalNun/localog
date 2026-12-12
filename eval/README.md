# Evaluation material (never committed)

This directory is for local quality evaluation: recordings, the protocols people actually wrote, and notes about what a generated protocol gets right or wrong.

Everything here except this README and `.gitignore` is ignored by Git. That is deliberate. Real meeting material is useful for honest evaluation, but it is not publication material and it is not a test fixture.

Suggested shape, one neutral directory per meeting:

```text
eval/<short-label>/
├── audio.<ext>        the recording
├── reference.md       the protocol a person wrote
└── notes.md            why the example is useful
```

A directory name can still reveal information, so keep labels generic.

## Running the harnesses

`run.py` wraps the ignored Rust harnesses (`src-tauri/src/eval_harness.rs`,
`e2e_harness.rs`) so evaluation is one command instead of environment variables:

```sh
python3 scripts/eval-runner.py check                                  # prerequisites, endpoint, installed models
python3 scripts/eval-runner.py transcribe eval/<label>                # full pipeline, keeps eval/<label>/.workspace
python3 scripts/eval-runner.py sweep eval/<label> --models qwen3.5:4b,gemma4:12b --seeds 7,8,9
python3 scripts/eval-runner.py generate eval/<label> --model qwen3.5:4b
python3 scripts/eval-runner.py report eval/<label>                    # summary.md for the newest run
python3 scripts/eval-runner.py outline eval/<label> --models qwen3.5:4b   # the milestone-1 experiment
```

Every command accepts `--dry-run`. `transcribe` also accepts `--fresh`, which
removes the kept `.workspace` first — a failed run leaves it holding the
recording's bytes, and the import boundary then (correctly) refuses the re-run.
The model paths in `eval/config.env` must point at copies outside the kept
workspace: the harness stages them into `.workspace/models`, and a source staged
onto itself is truncated by its own copy.

Every command accepts `--dry-run`. Configuration comes from flags, the
environment, or `eval/config.env` (also ignored): sidecar and model paths,
language, context/output sizes, seeds, vocabulary, and the endpoint.

`LOCALOG_PROVIDER_ENDPOINT` (default `http://127.0.0.1:11434`) points the
sweep/topic harnesses at another machine — for example one holding the larger
models that do not fit a laptop. The API flavor is detected by probing the
address (`/api/version` → Ollama, `/v1/models` → OpenAI-compatible such as LM
Studio or llama-server, `/v1/messages` → Anthropic-compatible), or forced with
`LOCALOG_PROVIDER_FORMAT=ollama|openai|anthropic`. The product's loopback-only
boundary is untouched: the override exists only in the `#[cfg(test)]` harnesses,
reads the address from the environment, and never from a stored setting. The
whole-pipeline run still generates through the local runtime.

## What leaves the machine

Running the material through the local application is local. Reading it in an assistant conversation is not: content shown to a hosted model leaves the device. Do not use an assistant to inspect sensitive evaluation material merely because it is convenient.

Useful measures can be computed locally: whether decisions and actions were captured, whether quantities survived, whether unsupported claims appeared, how long the output is, and how much editing it required. The person who wrote the reference remains the best judge of whether the wording is good.

Prefer, in order: a meeting with no client or personal content, a redacted copy, or a synthetic re-enactment. Use a genuinely sensitive recording only when the whole evaluation loop stays on the device.

## The denylist

`eval/redacted-names.txt` holds the names that were removed from the source on
30 August 2026, one per line. `src/lib/redactedNames.test.ts` reads it and fails
if any of them reappears in a tracked file.

It lives here, and not beside the test, for the same reason everything else here
does: it is real material. A clone without this file skips the check and says so,
which is correct — a machine with no reference meeting has nothing to protect.

Add to it whenever new material is evaluated. The stem is enough; matching is
case-insensitive and by substring, so a surname catches its inflections.
