# Coverage Collection and Sampling

The collection and selection stages produce a function definition in the local source tree, its uncovered lines, and the weights used to select its file and the function itself. Report formats, function boundaries, and coverage states can come from different sources. For example, coverage.py identifies missing lines in a Python file, and the syntax tree for the same file supplies the start and end of each function.

## Toolchain configuration and collection plans

The user maps tool names to executable paths. Build information and source path mappings are optional. Local paths supplied as flags use the current working directory. Paths in TOML use the directory containing the run file. The following tables belong in the run file for the mixed-language example.

```toml
[toolchain.tools]
llvm-profdata = "/usr/bin/llvm-profdata"
llvm-cov = "/usr/bin/llvm-cov"
coverage = "/usr/bin/coverage"

[toolchain.build]
directory = "/build/editor"
binaries = ["/build/editor/settings-test"]

[[toolchain.source_map]]
from = "/ci/checkout/editor"
to = "/work/editor"
```

The planner receives the source and coverage root paths, artifact inventory, configured build and binary paths, discovered GCC notes, and the paths, versions, and help output of configured tools. It returns a versioned plan. Each task consumes a set of artifacts and produces one line coverage report. To import an existing report, set `steps` to an empty array and `report.path` to the input report. When both raw data and a report derived from it are present, choose one collection path and record the source to prevent duplicate imports.

Rust validates the plan against the schema and checks task IDs for uniqueness. For tasks that run tools, it checks the declared report, `stdout_file`, and destinations supplied through recognized output options such as `-o` and `--output-file`. These paths must be available inside the task workspace. The initial plan also rejects destination collisions between tasks.

Inputs and working directories must exist, and each tool name must resolve to a configured executable. Rust runs the steps in order and passes arguments directly to each process. The operating system permissions of the invoking user govern each tool's filesystem access, including files the tool opens independently of its declared outputs. Rust checks each exit status and imports a task's records after the report parses in the declared format. [Plan schema](contracts/collection-plan.schema.json) and [complete example](examples/collection-plan.json)

| Tool and artifacts | Collection strategy | Line data |
| --- | --- | --- |
| GCC/gcov with matching `.gcda` and `.gcno` files | When the files share a directory and the installed version supports it, use `lcov --capture --all --directory BUILD --gcov-tool GCOV --output-file OUT`. If the baseline and runtime counts require separate passes, merge the results. For separate artifact directories, supply the build directory using the installed version's options. | Read LCOV `SF` and `DA` records or per-file line records in gcov JSON. Decompress compressed gcov JSON before parsing. |
| LLVM source-based coverage with `.profraw` or `.profdata` | Merge raw profiles, then run `llvm-cov export -format=lcov` with the executable and relevant libraries from the matching build. A merged profile can be exported directly. | Read LCOV line records. The coverage mapping in the binaries must match the profile. |
| Python with a coverage.py database or data shards | Run `coverage json` in the corresponding Python environment. Combine any shards in a temporary directory first. | Read `executed_lines`, `missing_lines`, and `excluded_lines`. Leave the hit count unset when the tool reports only execution status. |

For other tools, the model can look for a way to export a supported format. If a tool provides only percentages, function totals, or an unsupported format, identify the missing line data or reader. Keep the artifact scope and diagnostics for each failed task. If the affected source files are unknown, identify the artifact by path and mark its scope as unknown.

## Source paths and line records

1. Read the source path from the report. Resolve a relative path against the recorded compilation directory, the tool's report root, or an explicitly configured base directory. Report ambiguity when multiple bases are plausible.
2. Apply the longest prefix mapping that matches complete path components, then resolve the resulting local path. Record missing files, out-of-range line numbers, and conflicting source checksums separately. Verify source revision information when available. Otherwise, record the assumption that the supplied source matches the coverage artifacts.
3. Index observations by canonical absolute path and physical line number. Retain the task ID, source artifact, coverage state, and optional raw hit count. When merging the same line from the same source revision, an executed observation takes precedence over an unexecuted observation, which takes precedence over an exclusion. A line absent from all sources has no measurement. Each distinct line with a final state of unexecuted contributes one unit of sampling weight.

If two translation units record zero hits and one hit for the same physical line of an inline function, that line is covered. A GCC translation unit with only a matching `.gcno` file can contribute a zero baseline if it belongs to the tested build and artifact collection is complete. A `.gcda` file with no matching coverage mapping produces a diagnostic. For an incomplete batch, report conclusions only for the measured scope.

## Candidate files and function boundaries

Expand component directories using whole path components. Intersect the resulting files with source files that have valid line measurements, deduplicate them, and send the candidates to the model for filtering. Keep target files with missing measurements in the diagnostics. [Model filtering protocol](agent.md)

For retained files, prefer symbols and definition boundaries from the coverage tool. Fill missing boundaries using a parser for the source language. Identify a function by file, qualified name, and definition location. For example, mangled symbols can distinguish C++ overloads, and syntax node ranges can distinguish nested Python functions. Count each physical line once when several template instantiations share the same source definition.

Assign an uncovered line to the function uniquely identified by its line record. Otherwise, use the unique innermost enclosing definition when one exists. Preserve the line number and reason when macro expansion, multiple functions on one line, or a missing parser leaves ownership ambiguous. Track executable lines outside functions, such as global initialization, separately. A file is eligible for sampling when at least one function has an uncovered line assigned to it.

## Weights, probabilities, and reproducibility

Let `U(f)` be the number of distinct measured, uncovered lines in eligible file `f`, including lines outside functions and lines with ambiguous ownership. Let `U(g)` be the number of uncovered lines uniquely assigned to function `g`. Let `F` be the set of eligible files and `G(f)` the functions with positive weight in file `f`.

```text
P(select file f)                 = U(f) / sum(U(i) for i in F)
P(select function g | file f)    = U(g) / sum(U(j) for j in G(f))
```

For each draw, sample an integer uniformly from `[0, total weight)` and select the first candidate whose cumulative weight exceeds that integer. Sort files by canonical path and functions by start position, end position, and qualified name. Record the algorithm version, seed, candidate order, and weights. Reproducing a selection requires the same values. Running the model's filtering step again may change the candidate set.

Suppose file A has six uncovered lines. Three belong to its first function, two to its second, and one to global initialization. File B has two uncovered lines, both in one function. The probability of selecting A is 6/8. Given A, the probability of selecting its first function is 3/5. The overall probability is 45%. The two function weights account for the denominator of five in the second draw.
