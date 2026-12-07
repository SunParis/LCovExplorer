//! Model-directed collection of independently verifiable line reports.
use crate::{
    config::Run,
    contract,
    model::{Model, parse_json},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use walkdir::WalkDir;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Report {
    pub path: PathBuf,
    pub format: String,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Step {
    pub tool: String,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub stdout_file: Option<PathBuf>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Task {
    pub id: String,
    pub reason: String,
    pub inputs: Vec<PathBuf>,
    pub steps: Vec<Step>,
    pub report: Report,
}
#[derive(Deserialize)]
struct Plan {
    tasks: Vec<Task>,
}

pub struct Collection<T> {
    pub tasks: Vec<(Task, T)>,
    pub diagnostics: Vec<String>,
}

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

fn outputs(task: &Task, work: &Path) -> Result<BTreeSet<PathBuf>> {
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

fn execute(run: &Run, task: &Task) -> Result<()> {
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
            format!(
                "{} {}",
                String::from_utf8_lossy(&output.stderr),
                String::from_utf8_lossy(&output.stdout)
            )
            .chars()
            .take(3000)
            .collect::<String>()
        );
    }
    ensure!(
        task.report.path.is_file(),
        "missing report {}",
        task.report.path.display()
    );
    Ok(())
}

pub fn collect<T>(
    run: &Run,
    model: &dyn Model,
    parse: impl Fn(&Task) -> Result<T>,
) -> Result<Collection<T>> {
    let mut tools = BTreeMap::new();
    for (name, path) in &run.tools.tools {
        let probe = |args: &[&str]| {
            Command::new(path)
                .args(args)
                .output()
                .map(|o| {
                    format!(
                        "{}{}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    )
                    .chars()
                    .take(6000)
                    .collect::<String>()
                })
                .unwrap_or_else(|e| e.to_string())
        };
        let subcommands: &[&str] = match path.file_name().and_then(|n| n.to_str()) {
            Some("coverage" | "coverage3") => &["json", "combine"],
            Some("llvm-cov") => &["export"],
            Some("llvm-profdata") => &["merge"],
            _ => &[],
        };
        let details: BTreeMap<_, _> = subcommands
            .iter()
            .map(|sub| (sub, probe(&[sub, "--help"])))
            .collect();
        tools.insert(
            name,
            json!({"path":path,"version":probe(&["--version"]),"help":probe(&["--help"]),"subcommands":details}),
        );
    }
    let inventory = |root: &Path| {
        WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .collect::<Vec<_>>()
    };
    let artifacts = inventory(&run.coverage);
    let notes: Vec<_> = run
        .tools
        .build
        .directory
        .as_ref()
        .map(|d| inventory(d))
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "gcno"))
        .collect();
    let workspace = tempfile::tempdir_in(run.work.path())?;
    let mut context = json!({"stage":"collection","schema":serde_json::from_str::<Value>(contract::PLAN)?,"workspace":workspace.path(),"source":run.source,"coverage":run.coverage,"artifacts":artifacts,"build":run.tools.build.directory,"notes":notes,"binaries":run.tools.build.binaries,"tools":tools});
    let mut collection = Collection {
        tasks: vec![],
        diagnostics: vec![],
    };
    let mut tasks = None;
    for _ in 0..2 {
        let attempt = plan(model, &context).and_then(|(tasks, diagnostics)| {
            let mut ids = BTreeSet::new();
            let mut destinations = BTreeSet::new();
            for task in &tasks {
                ensure!(ids.insert(&task.id), "duplicate task ID {}", task.id);
                for output in outputs(task, workspace.path())? {
                    ensure!(
                        destinations.insert(output.clone()),
                        "conflicting output {}",
                        output.display()
                    );
                }
            }
            Ok((tasks, diagnostics))
        });
        match attempt {
            Ok(value) => {
                tasks = Some(value);
                break;
            }
            Err(e) => context["error"] = json!(format!("{e:#}")),
        }
    }
    let (tasks, diagnostics) = tasks
        .with_context(|| format!("collection plan for {artifacts:?}: {}", context["error"]))?;
    // Keep generated reports available through parsing and downstream diagnostics.
    collection.diagnostics.extend(diagnostics);
    let _ = workspace.keep();
    for task in tasks {
        let attempt = |t: &Task| {
            execute(run, t)?;
            parse(t)
        };
        match attempt(&task) {
            Ok(result) => collection.tasks.push((task, result)),
            Err(first) => {
                let retry = tempfile::tempdir_in(run.work.path())?;
                let mut repair = context.clone();
                repair["workspace"] = json!(retry.path());
                repair["failed_task"] = json!(task);
                repair["error"] = json!(format!("{first:#}"));
                let result = plan(model, &repair).and_then(|(mut tasks, _)| {
                    ensure!(
                        tasks.len() == 1 && tasks[0].id == task.id,
                        "repair must retain task ID"
                    );
                    let fixed = tasks.remove(0);
                    outputs(&fixed, retry.path())?;
                    let result = attempt(&fixed)?;
                    Ok((fixed, result))
                });
                match result {
                    Ok(result) => {
                        let _ = retry.keep();
                        collection.tasks.push(result);
                    }
                    Err(e) => collection.diagnostics.push(format!(
                        "{} {:?}: {first:#}; repair: {e:#}",
                        task.id, task.inputs
                    )),
                }
            }
        }
    }
    if collection.tasks.is_empty() {
        bail!("collection failed: {}", collection.diagnostics.join("\n"))
    }
    Ok(collection)
}
