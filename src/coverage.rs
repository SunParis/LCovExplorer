//! Atomic import and reconciliation of measured physical lines.
use crate::{collection::Task, config::Run};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::PathBuf;

/// Coverage of one physical line in a single observation.
///
/// Variant order defines precedence across reports. Taking the maximum keeps any
/// hit, and an explicit miss takes precedence over an exclusion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum State {
    /// The producer excluded this line from its measurement.
    Excluded,
    /// The producer measured the line and recorded no execution.
    Missed,
    /// The producer observed at least one execution.
    Covered,
}

/// A line measurement together with the task and report that supplied it.
#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Debug)]
pub struct Observation {
    /// Coverage classification used when reconciling multiple reports.
    pub state: State,
    /// Execution count when available. `Some(0)` is a measured zero.
    pub count: Option<u64>,
    /// Producer's function name for this line, when available for ownership lookup.
    pub symbol: Option<String>,
    /// Identifier of the collection task that supplied the record.
    pub task: String,
    /// Canonical path of the parsed report containing the measurement.
    pub artifact: PathBuf,
}

/// A function's source extent and name, obtained from coverage metadata or syntax.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Debug)]
pub struct Definition {
    /// First physical line, counting from one.
    pub start: usize,
    /// Starting column. Zero indicates an unavailable column in imported metadata.
    pub column: usize,
    /// Last physical line, inclusive.
    pub end: usize,
    /// Ending column. Zero is used when the report omits it.
    pub end_column: usize,
    /// Name from the coverage producer or a qualified name from the source parser.
    pub name: String,
}

/// Measurements and function boundaries for one resolved source file.
#[derive(Default)]
pub struct FileData {
    /// Distinct observations keyed by one-based line number. Absent lines have no measurement.
    pub lines: BTreeMap<usize, BTreeSet<Observation>>,
    /// Distinct function extents supplied by coverage producers.
    pub functions: BTreeSet<Definition>,
}

impl FileData {
    /// Returns missed lines in ascending order after reconciling all observations per line.
    ///
    /// ```
    /// use lcov_explorer::coverage::{FileData, Observation, State};
    ///
    /// let mut file = FileData::default();
    /// for (task, line, state) in [
    ///     ("unit", 7, State::Missed),
    ///     ("unit", 9, State::Missed),
    ///     ("integration", 9, State::Covered),
    /// ] {
    ///     file.lines.entry(line).or_default().insert(Observation {
    ///         state,
    ///         count: None,
    ///         symbol: None,
    ///         task: task.into(),
    ///         artifact: format!("/reports/{task}.json").into(),
    ///     });
    /// }
    /// assert_eq!(file.missed(), [7]);
    /// ```
    pub fn missed(&self) -> Vec<usize> {
        self.lines
            .iter()
            .filter(|(_, obs)| obs.iter().map(|o| o.state).max() == Some(State::Missed))
            .map(|(line, _)| *line)
            .collect()
    }
}

/// Coverage records keyed by canonical source path, with import diagnostics.
#[derive(Default)]
pub struct Index {
    /// Per-file measurements that resolved to the source tree.
    pub files: BTreeMap<PathBuf, FileData>,
    /// Distinct diagnostics about measurement gaps and source revision assumptions.
    pub diagnostics: BTreeSet<String>,
}

impl Index {
    /// Unions measurements, function definitions, and diagnostics across tasks.
    /// Repeated imports of identical observations leave the index unchanged.
    pub fn merge(&mut self, other: Self) {
        self.diagnostics.extend(other.diagnostics);
        for (path, data) in other.files {
            let target = self.files.entry(path).or_default();
            target.functions.extend(data.functions);
            for (line, records) in data.lines {
                target.lines.entry(line).or_default().extend(records);
            }
        }
    }
}

struct RawLine {
    line: usize,
    state: State,
    count: Option<u64>,
    symbol: Option<String>,
    checksum: Option<String>,
}
impl RawLine {
    fn counted(line: usize, count: u64) -> Self {
        Self {
            line,
            state: if count == 0 {
                State::Missed
            } else {
                State::Covered
            },
            count: Some(count),
            symbol: None,
            checksum: None,
        }
    }
}
#[derive(Default)]
struct RawFile {
    name: PathBuf,
    base: Option<PathBuf>,
    lines: Vec<RawLine>,
    functions: Vec<Definition>,
}

fn lcov(text: &str) -> Result<Vec<RawFile>> {
    let mut files = Vec::new();
    let mut current = None::<RawFile>;
    let mut locations = BTreeMap::new();
    for row in text.lines() {
        if let Some(path) = row.strip_prefix("SF:") {
            ensure!(current.is_none(), "missing end_of_record");
            current = Some(RawFile {
                name: path.into(),
                ..Default::default()
            });
            locations.clear();
        } else if row == "end_of_record" {
            files.push(current.take().context("end without SF")?);
        } else if let Some(record) = row.strip_prefix("DA:") {
            let file = current.as_mut().context("DA without SF")?;
            let mut fields = record.split(',');
            let mut line = RawLine::counted(
                fields.next().context("DA line")?.parse()?,
                fields.next().context("DA count")?.parse()?,
            );
            line.checksum = fields.next().map(str::to_owned);
            ensure!(fields.next().is_none(), "invalid DA record");
            file.lines.push(line);
        } else if let Some(record) = row.strip_prefix("FNL:") {
            let mut fields = record.split(',');
            let id = fields.next().context("function id")?;
            let start = fields.next().context("function start")?.parse::<usize>()?;
            if let Some(end) = fields.next() {
                locations.insert(id, (start, end.parse::<usize>()?));
            }
        } else if let Some(record) = row.strip_prefix("FNA:") {
            let fields: Vec<_> = record.splitn(3, ',').collect();
            ensure!(fields.len() == 3, "invalid FNA");
            if let Some(&(start, end)) = locations.get(fields[0]) {
                current
                    .as_mut()
                    .context("FNA without SF")?
                    .functions
                    .push(Definition {
                        start,
                        end,
                        column: 0,
                        end_column: 0,
                        name: fields[2].into(),
                    });
            }
        } else if let Some(record) = row.strip_prefix("FN:") {
            let mut fields = record.splitn(3, ',');
            let start = fields.next().context("FN start")?.parse()?;
            if let (Some(Ok(end)), Some(name)) = (fields.next().map(str::parse), fields.next()) {
                current
                    .as_mut()
                    .context("FN without SF")?
                    .functions
                    .push(Definition {
                        start,
                        end,
                        column: 0,
                        end_column: 0,
                        name: name.into(),
                    });
            }
        } else if !row.trim().is_empty() {
            ensure!(row.contains(':'), "malformed LCOV record: {row}");
        }
    }
    ensure!(
        current.is_none() && !files.is_empty(),
        "incomplete or empty LCOV report"
    );
    Ok(files)
}

#[derive(Deserialize)]
struct PythonFile {
    executed_lines: Vec<usize>,
    missing_lines: Vec<usize>,
    excluded_lines: Vec<usize>,
}
#[derive(Deserialize)]
struct PythonReport {
    files: BTreeMap<PathBuf, PythonFile>,
}

fn python(text: &str) -> Result<Vec<RawFile>> {
    let report: PythonReport = serde_json::from_str(text)?;
    Ok(report
        .files
        .into_iter()
        .map(|(name, data)| {
            let mut file = RawFile {
                name,
                ..Default::default()
            };
            for (state, lines) in [
                (State::Covered, data.executed_lines),
                (State::Missed, data.missing_lines),
                (State::Excluded, data.excluded_lines),
            ] {
                file.lines.extend(lines.into_iter().map(|line| RawLine {
                    line,
                    state,
                    count: None,
                    symbol: None,
                    checksum: None,
                }));
            }
            file
        })
        .collect())
}

#[derive(Deserialize)]
struct GcovLine {
    line_number: usize,
    count: u64,
    function_name: Option<String>,
}
#[derive(Deserialize)]
struct GcovFunction {
    name: String,
    start_line: usize,
    end_line: usize,
    #[serde(default)]
    start_column: usize,
    #[serde(default)]
    end_column: usize,
}
#[derive(Deserialize)]
struct GcovFile {
    file: PathBuf,
    lines: Vec<GcovLine>,
    #[serde(default)]
    functions: Vec<GcovFunction>,
}
#[derive(Deserialize)]
struct GcovReport {
    current_working_directory: Option<PathBuf>,
    files: Vec<GcovFile>,
}

fn gcov(text: &str) -> Result<Vec<RawFile>> {
    let report: GcovReport = serde_json::from_str(text)?;
    Ok(report
        .files
        .into_iter()
        .map(|f| RawFile {
            name: f.file,
            base: report.current_working_directory.clone(),
            lines: f
                .lines
                .into_iter()
                .map(|r| RawLine {
                    symbol: r.function_name,
                    ..RawLine::counted(r.line_number, r.count)
                })
                .collect(),
            functions: f
                .functions
                .into_iter()
                .map(|f| Definition {
                    name: f.name,
                    start: f.start_line,
                    column: f.start_column,
                    end: f.end_line,
                    end_column: f.end_column,
                })
                .collect(),
        })
        .collect())
}

fn resolve(run: &Run, task: &Task, file: &RawFile) -> Result<PathBuf> {
    let mut candidates = BTreeSet::new();
    let mut bases = Vec::new();
    if let Some(base) = &file.base {
        bases.push(base.as_path());
    } else {
        bases.push(run.source.as_path());
        bases.extend(task.steps.last().map(|s| s.cwd.as_path()));
        bases.extend(run.tools.build.directory.as_deref());
        bases.extend(task.report.path.parent());
    }
    for base in bases {
        let path = base.join(&file.name);
        let mapped = run
            .tools
            .source_map
            .iter()
            .filter(|m| path.starts_with(&m.from))
            .max_by_key(|m| m.from.components().count());
        let path = if let Some(m) = mapped {
            m.to.join(path.strip_prefix(&m.from)?)
        } else {
            path
        };
        if let Ok(full) = path.canonicalize()
            && full.starts_with(&run.source)
            && full.is_file()
        {
            candidates.insert(full);
        }
    }
    ensure!(
        candidates.len() == 1,
        "missing or ambiguous source {} ({candidates:?})",
        file.name.display()
    );
    candidates.pop_first().context("missing source")
}

/// Reads a task's LCOV, gcov JSON, or coverage.py JSON report, including gzip input.
///
/// A malformed report fails the import as a whole. Unresolved source paths,
/// out-of-range line records, and checksum mismatches are skipped with diagnostics.
pub fn read(run: &Run, task: &Task) -> Result<Index> {
    let bytes = fs::read(&task.report.path)?;
    let mut text = String::new();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(bytes.as_slice()).read_to_string(&mut text)?;
    } else {
        text = String::from_utf8(bytes)?;
    }
    let raw = match task.report.format.as_str() {
        "lcov" => lcov(&text)?,
        "coverage-py-json" => python(&text)?,
        "gcov-json" => gcov(&text)?,
        other => bail!("unknown report format {other}"),
    };
    let mut index = Index::default();
    let artifact = task.report.path.canonicalize()?;
    let mut unverified = false;
    for file in raw {
        let path = match resolve(run, task, &file) {
            Ok(p) => p,
            Err(e) => {
                index
                    .diagnostics
                    .insert(format!("{}: {e}", artifact.display()));
                continue;
            }
        };
        let content = fs::read_to_string(&path)?;
        let lines: Vec<_> = content.lines().collect();
        let data = index.files.entry(path.clone()).or_default();
        data.functions.extend(
            file.functions
                .into_iter()
                .filter(|f| f.start > 0 && f.start <= f.end && f.end <= lines.len()),
        );
        for record in file.lines {
            let Some(line) = record.line.checked_sub(1).and_then(|i| lines.get(i)) else {
                index.diagnostics.insert(format!(
                    "{}: {}:{} out of range",
                    artifact.display(),
                    path.display(),
                    record.line
                ));
                continue;
            };
            if let Some(sum) = record.checksum {
                if sum != STANDARD_NO_PAD.encode(md5::compute(line.as_bytes()).0) {
                    index.diagnostics.insert(format!(
                        "{}: {}:{} checksum mismatch",
                        artifact.display(),
                        path.display(),
                        record.line
                    ));
                    continue;
                }
            } else {
                unverified = true
            }
            data.lines
                .entry(record.line)
                .or_default()
                .insert(Observation {
                    state: record.state,
                    count: record.count,
                    symbol: record.symbol,
                    artifact: artifact.clone(),
                    task: task.id.clone(),
                });
        }
    }
    if unverified {
        index.diagnostics.insert(format!(
            "{}: source revision assumed to match (no line checksum)",
            task.id
        ));
    }
    Ok(index)
}
