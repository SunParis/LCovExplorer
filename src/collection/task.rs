//! Serializable tasks exchanged with the coverage planner.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Line report to import when a collection task finishes.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Report {
    /// Path to an existing input report or to the generated report in the task workspace.
    pub path: PathBuf,
    /// Parser identifier from the collection contract, such as `lcov` or `gcov-json`.
    pub format: String,
}

/// One invocation of a configured coverage tool.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Step {
    /// Toolchain name used to look up the executable.
    pub tool: String,
    /// Arguments passed directly to the executable, excluding its name.
    pub argv: Vec<String>,
    /// Working directory in which the tool resolves relative paths.
    pub cwd: PathBuf,
    /// Optional new workspace file that receives the tool's standard output.
    pub stdout_file: Option<PathBuf>,
}

/// Independent collection unit for a group of coverage artifacts.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Task {
    /// Unique plan identifier retained when the model repairs this task.
    pub id: String,
    /// Planner's explanation of how these inputs contribute line measurements.
    pub reason: String,
    /// Existing artifacts required by the task, including any report imported directly.
    pub inputs: Vec<PathBuf>,
    /// Ordered tool invocations. An empty list imports a declared input report.
    pub steps: Vec<Step>,
    /// Final report passed to the parser after the steps succeed.
    pub report: Report,
}
