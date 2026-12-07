//! Orchestrate discovery, independent collection tasks, selection, and reporting.
use crate::{
    collection,
    config::{Outcome, Run},
    coverage::{self, Index},
    model::Model,
    project, report,
    selection::{self, Selected},
    source::Source,
};
use anyhow::{Context, Result, ensure};
use std::thread;

/// Runs component discovery and coverage collection concurrently, then samples and reports.
///
/// If discovery returns multiple candidates, `choose` receives the numbered menu
/// and its size. Return a zero-based index to continue with the collected data,
/// or `None` to return [`Outcome::Clarification`]. A partial collection can
/// produce a report when the successfully measured files contain an eligible function.
pub fn analyze(
    run: &Run,
    tree: &Source,
    model: &dyn Model,
    choose: impl FnOnce(&str, usize) -> Result<Option<usize>>,
) -> Result<Outcome> {
    let (discovery, collection) = thread::scope(|scope| -> Result<_> {
        let listing = scope.spawn(|| project::discover(tree, model, &run.target));
        let artifacts =
            scope.spawn(|| collection::collect(run, model, |task| coverage::read(run, task)));
        let found = listing
            .join()
            .map_err(|_| anyhow::anyhow!("discovery worker panicked"))?;
        let measured = artifacts
            .join()
            .map_err(|_| anyhow::anyhow!("collection worker panicked"))?;
        Ok((
            found.context("component discovery")?,
            measured.context("coverage collection")?,
        ))
    })?;
    let mut index = Index::default();
    let mut scope = Vec::new();
    for (task, records) in collection.tasks {
        scope.push(format!(
            "Collected {} ({}) from {:?}, {} measured source files. {}",
            task.id,
            task.report.format,
            task.inputs,
            records
                .files
                .values()
                .filter(|d| !d.lines.is_empty())
                .count(),
            task.reason
        ));
        index.merge(records);
    }
    for msg in collection.diagnostics {
        index
            .diagnostics
            .insert(format!("Partial collection: {msg}"));
    }
    if discovery.candidates.is_empty() {
        return Ok(Outcome::NoCandidates(format!(
            "No supported target location. {}\n{}",
            discovery.diagnostic,
            index
                .diagnostics
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        )));
    }
    let selected = if discovery.candidates.len() == 1 {
        0
    } else {
        let choices = discovery
            .candidates
            .iter()
            .enumerate()
            .map(|(i, c)| {
                format!(
                    "{}. {}: {}",
                    i + 1,
                    c.meaning,
                    c.locations
                        .iter()
                        .map(|l| l.path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let Some(i) = choose(&choices, discovery.candidates.len())? else {
            return Ok(Outcome::Clarification(choices));
        };
        ensure!(
            i < discovery.candidates.len(),
            "component choice out of range"
        );
        i
    };
    let component = &discovery.candidates[selected];
    match selection::select(tree, model, component, &index, run.seed)
        .context("candidate selection")?
    {
        Selected::Empty(msg) => Ok(Outcome::NoCandidates(format!(
            "{msg}\n{}",
            scope.join("\n")
        ))),
        Selected::Found(pick) => Ok(Outcome::Complete(report::generate(
            tree,
            model,
            &discovery.project,
            component,
            &pick,
            &scope,
        )?)),
    }
}
