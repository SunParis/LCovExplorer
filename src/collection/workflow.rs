//! Collect independent reports and give failed tasks one isolated repair attempt.

use super::execution;
use super::inventory;
use super::plan;
use super::task::Task;
use crate::config::Run;
use crate::model::Model;
use anyhow::{Result, bail};

/// Successfully parsed tasks and diagnostics about the remainder of the collection.
pub struct Collection<T> {
    /// Completed tasks paired with their parser results, in plan order.
    pub tasks: Vec<(Task, T)>,
    /// Unsupported artifact groups and tasks that failed after repair.
    pub diagnostics: Vec<String>,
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
        let first = match attempt(&task) {
            Ok(value) => {
                collection.tasks.push((task, value));
                continue;
            }
            Err(error) => error,
        };
        // A failed tool may have created partial output. Repair in a fresh directory.
        let retry = tempfile::tempdir_in(run.work.path())?;
        let repaired = plan::repair(
            model,
            context.clone(),
            &task,
            &first,
            retry.path(),
            &mut collection.diagnostics,
        )
        .and_then(|fixed| {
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
