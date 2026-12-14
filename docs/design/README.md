# LCovExplorer Software Design

**Version** 0.1 | **Status** Ready for review | **Implementation language** Rust

## 1. Goals and use case

A maintainer has a source tree and coverage data from a test run. They want to know what else to test in a particular feature. For example, given the target "how the editor loads user settings," the agent selects a function, explains its role in loading settings, and describes the inputs that could reach each group of uncovered lines. A successful analysis reports one file, one function in that file, and all confirmed uncovered lines attributable to that function.

Each local run analyzes the source revision and test data the user supplies. The model infers test inputs from the source. A subsequent test run measures any increase in coverage.

## 2. Command-line interface

Supply every analysis setting as a flag, or pass one complete TOML file with `lcov-explorer analyze --config run.toml`. Mixing these forms is a usage error (exit 2) checked before opening the file or starting either analysis stage. The report goes to standard output and diagnostics go to standard error. [Complete TOML example](examples/run.toml)

| CLI flag | TOML field | Meaning |
| --- | --- | --- |
| `--source DIR` | `source` | Required source root for path resolution, function definitions and report citations. |
| `--coverage DIR` | `coverage` | Required directory containing raw artifacts or exported line reports. |
| `--target TEXT` | `target` | Required natural-language component description. |
| `--model-url URL` | `llm.url` | Required OpenAI-compatible service endpoint. |
| `--model-name NAME` | `llm.model-name` | Required model identifier. |
| `--api-key KEY` | `llm.api-key` | Required bearer credential. The active TOML file is excluded from source queries. |
| `--effort LEVEL` | `llm.effort` | Optional reasoning effort sent to the model. |
| `--max-retries N` | `llm.max-retries` | Additional attempts per model call, default 10. Zero permits one attempt. |
| `--seed N` | `seed` | Optional sampling seed, default 42. Zero is a valid explicit seed. |
| `--tool NAME=PATH` | `[toolchain.tools]` | Named executables available for collection. Repeat the flag once per tool. Existing reports can be imported with an empty tool list. |
| `--build-directory DIR` | `toolchain.build.directory` | Optional directory containing build-time coverage mappings. |
| `--binary PATH` | `toolchain.build.binaries` | Instrumented binaries or libraries in order. Repeat the flag for each path. |
| `--source-map FROM=TO` | `[[toolchain.source_map]]` | Repeat once per build-time prefix and local replacement. Each TOML entry has `from` and `to` fields. |

Relative local paths are resolved against the current working directory in flag mode and the directory containing the resolved TOML file in file mode. A mapping's `from` prefix matches the spelling in the coverage data. Markdown is the default report format.

## 3. Runtime architecture

```mermaid
flowchart TD
    CLI[CLI arguments and run configuration] --> L[Model reads source and locates the component]
    CLI --> P[Model plans collection from artifacts and tool versions]
    P --> R[Rust runs the plan and parses line records]
    L --> J[Intersect files by absolute source path]
    R --> J
    J --> C[Model filters files and gives reasons]
    C --> S[Rust assigns lines to functions and samples a file and function]
    S --> E[Model explains uncovered lines using project, file, and function context]
    E --> V[Rust validates line numbers and references and writes the report]
```

Component discovery and coverage collection run concurrently. Rust parses the coverage reports locally and intersects the measured files with the discovered component. The project summary and supporting references travel with the component scope. The configured model endpoint receives paths, source excerpts, tool diagnostics, and measurements. [Source inventory and model access](../../README.md#what-the-model-can-read)

| Rust module | Inputs | Responsibilities and results |
| --- | --- | --- |
| `analysis` | Run configuration, source inventory, model client, component chooser | Coordinates discovery and collection, merges successful task indexes, and passes the combined measurements to selection and reporting. |
| `model` | Client settings at initialization, then instructions, context, and an optional output validator per call | Sends requests, checks replies, and manages retries for each independent call. |
| `project` | Source root, target description, model client | Returns the project summary, component files or directories, and supporting source references. For an ambiguous target, returns candidate interpretations and paths. |
| `collection` | Run configuration, model client, report parser | Inventories artifacts and tools, requests a collection plan, validates and executes tasks, and requests repairs for failures. Returns parsed results and collection diagnostics. |
| `coverage` | Source root, path mappings, task and report | Parses line records and available function symbols, resolves source paths, and returns a per-task index with import diagnostics. |
| `selection` | Component scope, line index, source, model client, seed | Intersects the file sets, validates filtering decisions, and assigns lines to functions. Returns the selected definition, uncovered lines, and sampling weights. |
| `report` | Project evidence, selected definition, measurements, source, model client | Validates the explanation and renders six analysis sections followed by measurement and sampling details. |

Modules identify files by canonical absolute paths in the current source tree. Line numbers start at 1 and both ends of a source range are inclusive. The module that owns the relevant data checks model-supplied paths and line numbers before passing them to the next stage.

## 4. Design decisions

| Decision | Rationale and tradeoffs |
| --- | --- |
| Collect coverage across the project before intersecting with the component | The first run may parse files outside the target, but collection can proceed alongside discovery. Scoping collection to component directories first would require discovery to finish and could miss object files in a separate build directory. |
| Let the model choose the tools and Rust parse their output | Projects using the same language can use different coverage tools. The model can plan commands around available artifacts, and Rust can check line measurements reproducibly. A new format requires either an export path to a supported format or a reader for that format. |
| Sample a file and then a function, weighting each draw separately | A file's weight includes measured uncovered lines outside functions. A single project-wide draw over functions can therefore give different probabilities. The recorded weights and seed allow reviewers to check the selection. |
| Read additional project context after selecting a function | Reading callers and tests for the selected file limits model input on large repositories. Different selections can require different source reads. |

## 5. Run outcomes and recovery

| Outcome | Condition | Caller-visible behavior |
| --- | --- | --- |
| Complete | An eligible function was selected and its report passed validation. | Return the report with the measured scope, skipped items, seed, and weights. If an independent collection task failed, identify the successful subset on which the report is based. |
| Clarification required | Source evidence supports distinct interpretations of the target. | Show each candidate's responsibility and paths. An interactive run reuses collected coverage after the user chooses. A non-interactive run returns the candidates so the user can refine the target and rerun. |
| No candidates | The target has no measurements, filtering removed all files, all measured lines were covered, or all uncovered lines lack a function assignment. | Identify the stage, relevant paths, measured scope, and counts. With partial collection, limit conclusions to the measured subset. |
| Failed | Inputs are invalid, all collection tasks failed, the model service failed, or report validation repeatedly failed. | Identify the stage, cause, and any required tool, data, or configuration. A retry replaces the failed stage's temporary results so counts are merged only once. |

The model client takes its retry limit at initialization. Each call starts with the full configured limit, which defaults to 10 retries. `Model::ask_with_validator` accepts an optional `Fn(&str) -> bool` predicate. Passing `None` or using `Model::ask` accepts any returned text. Timeouts, transient HTTP failures, malformed responses, and rejected output consume the same allowance.

After the last attempt, the model layer returns `Err` with the stage, attempt count, and last failure. Callers can check `error.is::<model::RetryExhausted>()` and inspect the original cause. Permanent HTTP errors such as 401 return immediately. The caller decides how to proceed. A failed collection repair becomes a diagnostic when another task succeeds. A failed final report propagates to the CLI as status 1.

Stages supply validation rules and feedback for rejected replies. A repeated domain error can end a correction early. A successful source query advances the conversation with a new call. Each repair after a tool or coverage parser failure uses a fresh workspace and a new model call. Explanation revisions reuse the selected function. [Sampling and reproducibility](coverage.md)

## 6. Design review references

| Review question | Reference |
| --- | --- |
| How does the agent collect coverage from different tools, merge it, and sample a function? | [Coverage collection and sampling](coverage.md) |
| How does the model interpret a component, explain a function, and produce a report? | [Agent decisions and reporting](agent.md) |
| What collection plan does the model send to Rust? | [Collection plan JSON Schema](contracts/collection-plan.schema.json) and [mixed-language example](examples/collection-plan.json) |
| How can a reviewer check the model's explanation of the selected function? | [Explanation JSON Schema](contracts/explanation.schema.json) and [example response with source references](examples/explanation.json) |
| Which measurable results establish that an implementation meets the design? | [Acceptance criteria](acceptance.md) |
