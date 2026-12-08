# LCovExplorer

LCovExplorer finds a component from a natural-language description, reads coverage from an existing test run, and selects an uncovered function. Its Markdown report explains the function in context, lists its measured uncovered lines, and suggests inputs that could reach them.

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

The client can retry a model request up to ten times after the initial attempt when a connection times out or the service returns a transient error. Collection sends failed commands, tool diagnostics, and parser errors back to the planner. Each repair uses a fresh workspace and preserves the successful tasks. Report revisions reuse the selected function and its measurements. Repeated validation errors and exhausted retry budgets end the affected operation with a diagnostic.

## Verification

Run `cargo test --locked` for the module and CLI scenarios. The real-tool tests use GCC, gcov, lcov, Clang, llvm-profdata, llvm-cov, and Python with coverage.py on Linux. The CLI scenarios use a local test endpoint and synthetic credentials. Additional checks and the worked report are in the [acceptance criteria](docs/design/acceptance.md).
