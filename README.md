# LCovExplorer

LCovExplorer finds a component from a natural-language description and reads coverage from an existing test run. It samples a file and then a function with at least one measured, uncovered line. Its Markdown report explains the function in context, lists its uncovered lines, and suggests inputs that could reach them.

## Run an analysis

Build the CLI with `cargo build --release --locked`. To supply all settings on the command line, pass the model endpoint, model name and API key along with the source directory, coverage directory and target component. Add tools for the coverage format you are collecting.

```sh
target/release/lcov-explorer analyze \
    --source /work/editor \
    --coverage /data/editor-tests \
    --target 'how the editor loads display settings' \
    --model-url https://example.org/v1 \
    --model-name your-model \
    --api-key "$MODEL_API_KEY" \
    --tool lcov=/usr/bin/lcov \
    --tool gcov=/usr/bin/gcov \
    --build-directory /build/editor > report.md
```

To read the same settings from one TOML file, copy the example, fill in your project paths and model credentials, and pass the file on its own. [Example run.toml](docs/design/examples/run.toml)

```sh
target/release/lcov-explorer analyze --config run.toml > report.md
```

Mixing `--config` with any analysis flag exits with status 2 before the file is opened. To migrate a split configuration, place the model settings in `[llm]` and move the old tools, build and source mapping tables under `toolchain` in the run file.

Both modes use sampling seed 42 by default. Set `--seed 7` on the command line or `seed = 7` at the top of the TOML file to choose a different draw. Relative local paths use the current working directory for flags and the configuration file's directory for TOML. The model URL accepts a base URL or a full chat completions or Responses endpoint. [All flags and TOML fields](docs/design/README.md#2-command-line-interface)

The collector reads LCOV, gcov JSON (including gzip), and coverage.py JSON. It can use matching build artifacts and configured tools to produce those formats. For LLVM source-based coverage, configure `llvm-cov`, `llvm-profdata`, and the instrumented binaries. For Python, configure `coverage` from the tested environment. See the [toolchain example and path mapping rules](docs/design/coverage.md).

Standard output carries the analysis result. Standard error carries tool and model diagnostics. Exit status 0 indicates a validated report, 3 requests clarification, and 4 indicates that no eligible function was found. Status 1 indicates analysis failure and 2 indicates invalid CLI usage. Interactive clarification reuses the coverage already collected.

The model client reads its retry limit once at initialization. By default each call allows **10 retries** after the first attempt. Set `--max-retries 3` in flag mode or `max-retries = 3` under `[llm]` in the run file to allow up to four attempts. Zero permits only the initial request. Timeouts, transient service failures, malformed replies, and output rejections share that call's limit.

When retries run out, the model returns an error to the caller. The CLI reports status 1 if analysis cannot continue. If a repair fails for one collection task, the analysis can still use the other tasks and report the missing measurements. Authentication errors return immediately.

A successful source query starts a new call. Repeated stage validation errors can end a correction early. When a coverage tool or report parser fails, collection asks the planner for a revised task in a fresh workspace and preserves successful tasks. Report revisions reuse the selected function and its measurements.

## What the model can read

The configured endpoint receives file and artifact paths, source excerpts, coverage measurements, and tool diagnostics. During analysis the model can list source files, search their text, and request line ranges. Source discovery walks the filesystem under `--source`, including regular files matched by `.gitignore`. It skips the active `--config` file and entries named `.git`, `.hg`, `target`, `node_modules`, `.venv`, or `__pycache__`. Keep other private files outside the source tree supplied for analysis.

Coverage tools run locally with the permissions of the user running the CLI. Reports contain absolute source and artifact paths. Review those paths before sharing a report.

## Verification

Run `cargo test --locked` for the module and CLI scenarios. The real-tool tests use GCC, gcov, lcov, Clang, llvm-profdata, llvm-cov, and Python with coverage.py on Linux. The CLI scenarios use a local test endpoint and synthetic credentials. Additional checks and the worked report are in the [acceptance criteria](docs/design/acceptance.md).
