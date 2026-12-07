//! Model-directed collection of independently verifiable line reports.

mod execution;
mod inventory;

use crate::{
    config::Run,
    contract,
    model::{Model, parse_json},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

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

#[derive(Deserialize)]
struct Plan {
    tasks: Vec<Task>,
}

/// Successfully parsed tasks and diagnostics about the remainder of the collection.
pub struct Collection<T> {
    /// Completed tasks paired with their parser results, in plan order.
    pub tasks: Vec<(Task, T)>,
    /// Unsupported artifact groups and tasks that failed after repair.
    pub diagnostics: Vec<String>,
}

fn plan(model: &dyn Model, data: &Value) -> Result<(Vec<Task>, Vec<String>)> {
    let instruction = "Plan line coverage collection using only the listed configured tools, their actual versions and provided artifacts. Return JSON matching schema. All generated files must be directly inside workspace. Named tool argv excludes executable. Use existing reports with steps:[] and report.path in inputs. Use absolute paths. Group per independent artifact family; do not count raw and derived reports twice. Account for lone matching gcno baseline, separated build directory, and matched LLVM binaries. For a single coverage.py database, use coverage json --data-file INPUT -o OUTPUT with cwd at source root. Combine only multiple shards, with --keep and a temporary --data-file. If a group cannot yield line records return an object with unsupported (an array of diagnostic strings with artifact paths) and plan (the schema object or null). For repairs return only the failed task, keep its ID and use the new workspace.";
    let value = parse_json(&model.ask(instruction, data)?)?;
    let mut diagnostics = Vec::new();
    let value = if value.get("unsupported").is_some() {
        diagnostics = serde_json::from_value(value["unsupported"].clone())?;
        if value["plan"].is_null() {
            bail!("unsupported coverage: {}", diagnostics.join(", "));
        }
        value["plan"].clone()
    } else {
        value
    };
    contract::validate(contract::PLAN, &value)?;
    Ok((serde_json::from_value::<Plan>(value)?.tasks, diagnostics))
}

fn initial_plan(
    model: &dyn Model,
    context: &mut Value,
    workspace: &Path,
) -> Result<(Vec<Task>, Vec<String>)> {
    for _ in 0..2 {
        let attempt = plan(model, context).and_then(|(tasks, diagnostics)| {
            let mut ids = BTreeSet::new();
            let mut destinations = BTreeSet::new();
            for task in &tasks {
                ensure!(ids.insert(&task.id), "duplicate task ID {}", task.id);
                for path in execution::output_paths(task, workspace)? {
                    ensure!(
                        destinations.insert(path.clone()),
                        "conflicting output {}",
                        path.display()
                    );
                }
            }
            Ok((tasks, diagnostics))
        });
        match attempt {
            Ok(plan) => return Ok(plan),
            Err(error) => context["error"] = json!(format!("{error:#}")),
        }
    }
    bail!(
        "collection plan for {}: {}",
        context["artifacts"],
        context["error"]
    )
}

fn repaired_task(
    model: &dyn Model,
    mut context: Value,
    failed: &Task,
    error: &anyhow::Error,
    workspace: &Path,
) -> Result<Task> {
    context["workspace"] = json!(workspace);
    context["failed_task"] = json!(failed);
    context["error"] = json!(format!("{error:#}"));
    let (mut tasks, _) = plan(model, &context)?;
    ensure!(
        tasks.len() == 1 && tasks[0].id == failed.id,
        "repair must retain task ID"
    );
    let fixed = tasks.remove(0);
    execution::output_paths(&fixed, workspace)?;
    Ok(fixed)
}

/// Plans collection from local artifacts and runs each task through `parse`.
///
/// A rejected initial plan can be corrected once. A tool or parser failure gives
/// that task one repair in a fresh workspace. Successful tasks survive failures
/// in other groups. An unusable plan or zero successful tasks returns an error.
pub fn collect<T>(
    run: &Run,
    model: &dyn Model,
    parse: impl Fn(&Task) -> Result<T>,
) -> Result<Collection<T>> {
    let workspace = tempfile::tempdir_in(run.work.path())?;
    let mut context = inventory::planning_context(run, workspace.path())?;
    let (tasks, diagnostics) = initial_plan(model, &mut context, workspace.path())?;
    // The enclosing run owns these files after the task workspace handle is dropped.
    let _ = workspace.keep();
    let mut collection = Collection {
        tasks: Vec::new(),
        diagnostics,
    };
    let attempt = |task: &Task| {
        execution::execute(run, task)?;
        parse(task)
    };
    for task in tasks {
        let first = match attempt(&task) {
            Ok(value) => {
                collection.tasks.push((task, value));
                continue;
            }
            Err(error) => error,
        };
        // A failed tool may have created partial output. Repair in a fresh directory.
        let retry = tempfile::tempdir_in(run.work.path())?;
        let repaired =
            repaired_task(model, context.clone(), &task, &first, retry.path()).and_then(|fixed| {
                let value = attempt(&fixed)?;
                Ok((fixed, value))
            });
        match repaired {
            Ok(result) => {
                let _ = retry.keep();
                collection.tasks.push(result);
            }
            Err(error) => collection.diagnostics.push(format!(
                "{} {:?}: {first:#}; repair: {error:#}",
                task.id, task.inputs
            )),
        }
    }
    if collection.tasks.is_empty() {
        bail!("collection failed: {}", collection.diagnostics.join("\n"))
    }
    Ok(collection)
}
