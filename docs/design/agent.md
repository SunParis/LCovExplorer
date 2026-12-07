# Agent Decisions and Reporting

This design defines what the model reads and returns at each stage and how Rust checks its response against source code and coverage data.

## Model inputs and outputs

| Stage | Model inputs | Model output | Rust validation |
| --- | --- | --- | --- |
| Locate the component | Target description, directory tree, project documentation, build targets, and symbol or call-site searches as needed | A project summary, an interpretation of the target, and one or more absolute paths with source references. If several interpretations are plausible, return the candidates. | Verify that paths exist within the source tree. Expand directories recursively by path component. Combine paths only when the evidence ties them to the same component. |
| Plan coverage collection | Build information, artifact inventory, tool paths, versions, and help output | Collection steps, expected report format, and rationale for each set of artifacts | Validate the plan against the contract. After execution, check process exit status and the actual report. [Collection plan schema](contracts/collection-plan.schema.json) |
| Filter candidate files | Files in both the component scope and the measured set, their contents, and the component's responsibilities | One decision and reason for keeping or excluding each file | Verify that every decision refers to a candidate and each candidate receives one decision. Keep files whose role is uncertain and flag them for review. Retain the original index for inspection. |
| Explain the function | Project and component evidence, selected file, function context, and measured uncovered lines | Descriptions of the project, file, and function, followed by groups of lines with behavior, suggested inputs in natural language, and source references | Validate the response structure, cited locations, and grouped line numbers before rendering the report. [Explanation schema](contracts/explanation.schema.json) |

For example, the model may exclude a C++ header that contains only declarations. It should keep a header with uncovered lines in a template or inline implementation belonging to the component. Each exclusion needs a reason grounded in the file's contents or the component's responsibilities.

## Context for the selected function

The report can summarize the project briefly. The model needs enough evidence to explain how the selected function contributes to the project. Once selection is complete, the report module gathers the following material as needed.

1. **Project and component.** Carry forward the project's purpose, the target component's responsibilities, and the source references found during discovery. Include this evidence alongside the function name and line numbers in the final model call.
2. **Selected file.** Supply its absolute path, main definitions, and relationships with other files. For a large file, read an outline of its definitions first, then the sections that establish its responsibilities.
3. **Selected definition.** Provide the qualified name, enclosing module or type, definition range, and complete function body with line numbers. Read callers, related types, and tests to determine where inputs originate and who uses the result or observes state changes. Long definitions may be read in sections with their original line numbers.
4. **Measurements.** Supply the uncovered lines assigned to the function in this run. The model follows control flow to infer the inputs, required state, execution path, and observable outcome for each group. Describe mutually exclusive branches separately. Identify unknown prerequisites or gaps in the evidence alongside the relevant suggestion.

## Report contents

| Section | Source and responsibilities |
| --- | --- |
| Project overview | The model summarizes the project's purpose and the target component's role using the project evidence. |
| File responsibilities | Rust supplies the absolute path. The model explains what the file handles, which other code it depends on or interacts with, and what data it processes. |
| Function location and responsibilities | Rust supplies the qualified name and inclusive definition range. The model explains the function's role, inputs, return value, and state changes. |
| Uncovered lines | Rust writes the exact set from the line index. Consecutive line numbers may be displayed as ranges. |
| Behavior of uncovered lines | For each group, the model describes the condition, action, and effect, with source references. |
| Inputs that could reach those lines | The model gives a natural-language input suggestion and prerequisites for each group. The report identifies these suggestions as inferences from the source. |

After structural validation, Rust checks that every source reference resolves to an existing path and line range, that each grouped line belongs to the selected function, and that the **union of all groups equals the measured set of uncovered lines**. If validation fails, return the missing, extra, or out-of-range lines to the model for revision. A valid reference establishes that the location exists. Reviewers assess the explanation itself against the cited source using the acceptance criteria.

## Worked report example

In the example editor, the existing test loaded settings with the theme explicitly set to `dark`. The agent locates `settings.resolve_theme` at lines 4 through 10 of `/work/editor/settings.py`. Lines 7 and 9 were uncovered. The caller, `display_options`, passes user settings to the function and uses its return value as the theme in the display options.

| Uncovered line | Behavior | Suggested input and expected result |
| --- | --- | --- |
| 7 | Use the system theme when the theme setting is missing. | Load settings that specify only a font. Looking up `theme` yields no value, so the function returns `system`. Check the theme in the resulting display options. |
| 9 | Fall back to the light theme when the user explicitly supplies an empty value. | Include the `theme` field and set it to the empty string. The resulting display options should contain `light`. |

The example source and model response use the same line numbers. After changing the example source, measure coverage again and validate the corresponding response. [Example source](examples/settings.py), [model response](examples/explanation.json), and [acceptance criteria](acceptance.md)
