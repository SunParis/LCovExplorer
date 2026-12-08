//! Collect independent reports and repair failed tasks in isolated workspaces.

use super::execution;
use super::inventory;
use super::plan;
use super::task::Task;
use crate::config::Run;
use crate::model::{MAX_RETRIES, Model};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Successfully parsed tasks and diagnostics about the remainder of the collection.
pub struct Collection<T> {
    /// Completed tasks paired with their parser results, in plan order.
    pub tasks: Vec<(Task, T)>,
    /// Unsupported artifact groups and tasks that failed after repair.
    pub diagnostics: Vec<String>,
}

/// Plans collection from local artifacts and runs each task through `parse`.
///
/// Rejected plans, tool failures and parser errors are returned to the planner.
/// Each failed task has a bounded repair budget and a fresh workspace per revision.
/// Successful tasks survive failures in other groups. An unusable plan or zero successful tasks returns an error.
pub fn collect<T>(
    run: &Run,
    model: &dyn Model,
    parse: impl Fn(&Task) -> Result<T>,
) -> Result<Collection<T>> {
    let workspace = tempfile::tempdir_in(run.work.path())?;
    let mut context = inventory::planning_context(run, workspace.path())?;
    let (tasks, diagnostics) = plan::initial(model, &mut context, workspace.path())?;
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
        match attempt(&task) {
            Ok(value) => collection.tasks.push((task, value)),
            Err(error) => {
                let id = task.id.clone();
                let inputs = task.inputs.clone();
                match recover(
                    run,
                    model,
                    task,
                    error,
                    context.clone(),
                    &mut collection.diagnostics,
                    attempt,
                ) {
                    Ok(result) => collection.tasks.push(result),
                    Err(error) => collection
                        .diagnostics
                        .push(format!("{id} {inputs:?}: {error:#}")),
                }
            }
        }
    }
    if collection.tasks.is_empty() {
        bail!("collection failed: {}", collection.diagnostics.join("\n"))
    }
    Ok(collection)
}

fn recover<T>(
    run: &Run,
    model: &dyn Model,
    mut failed: Task,
    first: anyhow::Error,
    mut feedback: Value,
    diagnostics: &mut Vec<String>,
    attempt: impl Fn(&Task) -> Result<T>,
) -> Result<(Task, T)> {
    let mut error = format!("{first:#}");
    let mut history = Vec::new();
    let mut seen = BTreeSet::new();
    for revision in 1..=MAX_RETRIES {
        let workspace = feedback["workspace"]
            .as_str()
            .expect("planner workspace path");
        let key = error.replace(workspace, "<workspace>");
        if !seen.insert(key) {
            break;
        }
        eprintln!(
            "Collection {} repair {revision}/{MAX_RETRIES}: {error}",
            failed.id
        );
        let retry = tempfile::tempdir_in(run.work.path())?;
        history.push(json!({"task": failed, "error": error}));
        feedback["history"] = json!(history);
        feedback["failed_task"] = json!(failed);
        feedback["error"] = json!(error);
        feedback["workspace"] = json!(retry.path());
        let raw = plan::ask(model, &feedback)?;
        let repaired = plan::repaired_task(&raw, &failed, retry.path(), diagnostics);
        match repaired {
            Ok(fixed) => {
                if let Some(fields) = feedback.as_object_mut() {
                    fields.remove("rejected_reply");
                }
                failed = fixed;
                match attempt(&failed) {
                    Ok(value) => {
                        let _ = retry.keep();
                        return Ok((failed, value));
                    }
                    Err(cause) => error = format!("{cause:#}"),
                }
            }
            Err(cause) => {
                feedback["rejected_reply"] = json!(raw.chars().take(2000).collect::<String>());
                error = format!("{cause:#}");
            }
        }
    }
    bail!("initial failure: {first:#}; repair: {error}")
}
