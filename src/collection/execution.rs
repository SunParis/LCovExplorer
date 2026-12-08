//! Validate task destinations and invoke configured coverage tools.

use super::task::Task;
use crate::config::Run;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

fn output_path(path: &Path, work: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path.starts_with(work)
            && !path.components().any(|p| p == Component::ParentDir),
        "output outside workspace: {}",
        path.display()
    );
    let parent = path.parent().context("output parent")?;
    ensure!(
        parent.canonicalize()?.starts_with(work) && !path.exists(),
        "output already exists or outside workspace: {}",
        path.display()
    );
    Ok(())
}

pub(super) fn output_paths(task: &Task, work: &Path) -> Result<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    if task.steps.is_empty() {
        ensure!(
            task.inputs.contains(&task.report.path),
            "existing report must be declared as input"
        );
        return Ok(paths);
    }
    paths.insert(task.report.path.clone());
    for step in &task.steps {
        if let Some(path) = &step.stdout_file {
            paths.insert(path.clone());
        }
        let mut args = step.argv.iter();
        while let Some(arg) = args.next() {
            let destination = if matches!(arg.as_str(), "-o" | "--output-file" | "--output") {
                args.next()
                    .map(String::as_str)
                    .context("missing output option value")?
            } else if let Some(v) = arg
                .strip_prefix("--output-file=")
                .or_else(|| arg.strip_prefix("--output="))
            {
                v
            } else {
                continue;
            };
            paths.insert(step.cwd.join(destination));
        }
    }
    for path in &paths {
        output_path(path, work)?;
    }
    Ok(paths)
}

pub(super) fn execute(run: &Run, task: &Task) -> Result<()> {
    for input in &task.inputs {
        ensure!(input.exists(), "missing input {}", input.display());
    }
    for step in &task.steps {
        ensure!(step.cwd.is_dir(), "missing cwd {}", step.cwd.display());
        ensure!(
            run.tools.tools.get(&step.tool).is_some_and(|p| p.is_file()),
            "unknown tool {}",
            step.tool
        );
    }
    for step in &task.steps {
        let mut command = Command::new(&run.tools.tools[&step.tool]);
        command
            .args(&step.argv)
            .current_dir(&step.cwd)
            .stdin(Stdio::null());
        if let Some(path) = &step.stdout_file {
            command.stdout(fs::File::create_new(path)?);
        }
        let output = command.output()?;
        eprintln!(
            "collection {}: {} {:?} ({})",
            task.id, step.tool, step.argv, output.status
        );
        ensure!(
            output.status.success(),
            "{} {}: {}",
            step.tool,
            output.status,
            diagnostic(&output)
        );
    }
    ensure!(
        task.report.path.is_file(),
        "missing report {}",
        task.report.path.display()
    );
    Ok(())
}

// Progress and warnings can fill the beginning of a tool's output. Include fatal
// lines and the tail so the planner can act on the underlying failure.
fn diagnostic(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let messages = format!("{stdout}\n{stderr}");
    let errors = messages
        .lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            lower.contains("error") || lower.contains("fatal")
        })
        .flat_map(|line| line.chars().chain(std::iter::once('\n')))
        .take(2000)
        .collect::<String>();
    let tail: Vec<_> = messages.chars().rev().take(1500).collect();
    format!("{}\n{}", errors, tail.into_iter().rev().collect::<String>())
}
