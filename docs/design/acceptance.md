# Acceptance Criteria

## Interface examples

Run the following commands from the repository root with a validator that supports JSON Schema 2020-12. Both commands should exit successfully. The first validates the plan the model sends to the runner. The second validates the explanation it sends to the report module.

```sh
uvx check-jsonschema --schemafile docs/design/contracts/collection-plan.schema.json docs/design/examples/collection-plan.json
uvx check-jsonschema --schemafile docs/design/contracts/explanation.schema.json docs/design/examples/explanation.json
```

For negative checks, copy the examples to a temporary directory. In the collection plan, change a step's `argv` from an array to a string. Schema validation should fail. In the explanation, change the first group's `lines` to `[6]`. The response should still pass schema validation. When the report module compares it with the measurements, it should flag line 6 as extra and line 7 as missing.

## Verify the suggested inputs against coverage

Run the following command from the repository root with coverage.py installed. The response refers to `/work/editor/settings.py`, which corresponds to `docs/design/examples/settings.py` in the repository. Reproduce the baseline, measure each suggested input separately, then measure both together. [Example response](examples/explanation.json)

```sh
python3 -B - <<'PY'
import json
import runpy
from pathlib import Path
from coverage import Coverage

examples = Path("docs/design/examples")
source = str((examples / "settings.py").resolve())
report = json.loads((examples / "explanation.json").read_text())
reported_lines = {line for group in report["groups"] for line in group["lines"]}

def measure(configs):
    coverage = Coverage(data_file=None, include=[source])
    with coverage.collect():
        display_options = runpy.run_path(source)["display_options"]
        themes = [display_options(config)["theme"] for config in configs]
    return themes, set(coverage.analysis2(source)[3])

baseline = [{"theme": "dark"}]
assert measure(baseline) == (["dark"], reported_lines)
assert reported_lines == {7, 9}
assert measure(baseline + [{"font": "mono"}]) == (["dark", "system"], {9})
assert measure(baseline + [{"theme": ""}]) == (["dark", "light"], {7})
assert measure(baseline + [{"font": "mono"}, {"theme": ""}]) == (
    ["dark", "system", "light"], set()
)
print("The suggested inputs reached lines 7 and 9, respectively.")
PY
```

## Implementation acceptance matrix

Use these scenarios during integration testing of the Rust implementation.

| Scenario | Input or action | Expected result |
| --- | --- | --- |
| Equivalent configuration modes | Analyze the same fixture using all flags and a single run TOML, with fixed model replies. Supply relative paths, multiple tools, binaries and prefix mappings. | Both commands produce the same report and seed 42. Setting the seed to 0 in either mode records 0. |
| Conflicting configuration modes | Combine each analysis flag with `--config missing.toml` in either order. | Each command returns exit status 2, writes a usage diagnostic to standard error and produces no report. |
| Mixed-language component across directories | A settings component includes LLVM-instrumented native code and Python code measured by coverage.py. An unrelated file has the same name as a target file. | Both tools export line records. The intersection includes the relevant files in both target directories. The unrelated file has zero weight or is absent from the candidate set. |
| Ambiguous component description | The target "configuration module" matches separate server and client implementations. | Return both sets of paths and describe their responsibilities. After the user selects the client, only its files participate in sampling. |
| Source paths and revisions | A prefix mapping resolves an old path to a unique file. Another record refers to a line past the end of its file. | Map the first record to the current absolute source path. Record the source and reason for the out-of-range record and exclude it from the weights. |
| Zero baseline and missing data | One artifact set contains a complete build and a separate zero baseline. Another contains only a counter file with no matching coverage map. | The first set contributes confirmed uncovered lines. The second yields a diagnostic identifying the missing mapping. Report the measured scope when results are partial. |
| Model filtering and header files | The target includes a header with uncovered inline code and an external generated file that can be excluded after inspection. | Keep the header, record the reason for excluding the generated file, and retain the original records. A physical line executed in any translation unit contributes zero sampling weight. |
| Two-stage weights and draw boundaries | File A has six uncovered lines, with three in its first function and two in its second. File B has two uncovered lines. Sort A before B. | A file draw of 5 selects A and 6 selects B. Given A, a function draw of 2 selects the first function and 3 selects the second. The same candidates, weights, order, algorithm version, and seed reproduce the selection. |
| No eligible function | Run three cases. All measured lines are covered, the file intersection is empty, or the only uncovered lines are outside functions. | Each run gives the corresponding reason for an empty selection. Diagnostics include files whose functions all have zero weight. |
| Explanation agrees with measurements | Select the example helper `resolve_theme` and ask the model to explain its two mutually exclusive fallback paths. | The report locates the definition at lines 4 through 10. The union of the groups is `{7, 9}`. The suggestions explain the effects of omitting the theme and explicitly setting it to an empty string. The seventh section records the measurements and sampling details. |
| Model retry limit | Return HTTP 503 followed by malformed output, then a valid reply. Exercise both configuration modes. | A limit of 1 returns an error after two requests. A limit of 2 accepts the third reply. Zero permits one request. Omitting the limit permits 11 total attempts per call. |
| Error handling by callers | Exhaust retries during report generation and, in a separate run, while repairing one of two collection tasks. | Report failure produces a diagnostic and status 1. A successful task with an eligible function still produces a report with a partial collection diagnostic and status 0. |
| Failed revisions | Supply invalid tool arguments, have the model repeatedly omit a group of lines, or make one collection task fail. | Use tool diagnostics to revise the collection plan. Report revisions retain the original function. Repeated domain errors can stop revisions early. Only successfully parsed task results enter the index. |
