# LCovExplorer

LCovExplorer finds a component from a natural-language description, reads coverage from an existing test run, and selects an uncovered function. Its Markdown report explains the function in context, lists its measured uncovered lines, and suggests inputs that could reach them.

## Run an analysis

Build the CLI with `cargo build --release --locked`. Supply the source revision used to produce the coverage data and a model configuration for an OpenAI-compatible endpoint.

```sh
target/release/lcov-explorer analyze \
    --model /path/to/model-config.toml \
    --source /work/editor \
    --coverage /data/editor-tests \
    --toolchain /path/to/toolchain.toml \
    --target 'how the editor loads display settings' \
    --seed 42 > report.md
```

The model configuration accepts a base URL or a full chat completions or Responses API URL.

```toml
[llm]
url = "https://example.org/v1"
api-key = "your-credential"
model-name = "your-model"
# Optional for models that support reasoning effort.
effort = "medium"
```

The toolchain configuration names the executables the agent may invoke. For example, to collect GCC coverage:

```toml
[tools]
lcov = "/usr/bin/lcov"
gcov = "/usr/bin/gcov"

[build]
directory = "/build/editor"
```

The collector reads LCOV, gcov JSON (including gzip), and coverage.py JSON. It can use matching build artifacts and configured tools to produce those formats. For LLVM source-based coverage, configure `llvm-cov`, `llvm-profdata`, and the instrumented binaries. For Python, configure `coverage` from the tested environment. See the [toolchain example and path mapping rules](docs/design/coverage.md).

Standard output carries the analysis result. Standard error carries tool and model diagnostics. Exit status 0 indicates a validated report, 3 requests clarification, and 4 indicates that no eligible function was found. Status 1 indicates analysis failure and 2 indicates invalid CLI usage. Interactive clarification reuses the coverage already collected.

The client can retry a model request up to ten times after the initial attempt when a connection times out or the service returns a transient error. Collection sends failed commands, tool diagnostics, and parser errors back to the planner. Each repair uses a fresh workspace and preserves the successful tasks. Report revisions reuse the selected function and its measurements. Repeated validation errors and exhausted retry budgets end the affected operation with a diagnostic.

## Verification

Run `cargo test --locked` for the module and CLI scenarios. The real-tool tests use GCC, gcov, lcov, Clang, llvm-profdata, llvm-cov, and Python with coverage.py on Linux. The CLI scenarios use a local test endpoint and synthetic credentials. Additional checks and the worked report are in the [acceptance criteria](docs/design/acceptance.md).
