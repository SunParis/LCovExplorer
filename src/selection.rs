//! Filter the measured component and select one weighted file and function.
use crate::{
    coverage::{Definition, Index},
    functions,
    model::Model,
    project::Component,
    source::Source,
};
use anyhow::{Context, Result, ensure};
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Deserialize, Serialize, Clone)]
pub struct Decision {
    pub path: PathBuf,
    pub keep: bool,
    pub reason: String,
}
#[derive(Serialize)]
pub struct Candidate {
    pub path: PathBuf,
    pub weight: usize,
    pub functions: Vec<(Definition, Vec<usize>)>,
    pub unassigned: Vec<usize>,
}
#[derive(Serialize)]
pub struct Selection {
    pub path: PathBuf,
    pub definition: Definition,
    pub lines: Vec<usize>,
    pub candidates: Vec<Candidate>,
    pub decisions: Vec<Decision>,
    pub diagnostics: Vec<String>,
    pub seed: u64,
    pub algorithm: &'static str,
}
pub enum Selected {
    Found(Box<Selection>),
    Empty(String),
}

fn pick(weights: impl IntoIterator<Item = usize>, mut ticket: usize) -> Result<usize> {
    for (i, weight) in weights.into_iter().enumerate() {
        if ticket < weight {
            return Ok(i);
        }
        ticket -= weight;
    }
    anyhow::bail!("sampling ticket outside cumulative weights")
}

pub fn select(
    tree: &Source,
    model: &dyn Model,
    component: &Component,
    index: &Index,
    seed: Option<u64>,
) -> Result<Selected> {
    let mut files = BTreeSet::new();
    let mut diagnostics: Vec<_> = index.diagnostics.iter().cloned().collect();
    for path in &component.files {
        if index.files.get(path).is_some_and(|d| !d.lines.is_empty()) {
            files.insert(path.clone());
        } else {
            diagnostics.push(format!("No measurements: {}", path.display()));
        }
    }
    let empty = |reason: &str, details: &[String]| {
        Selected::Empty(format!("{reason}\n{}", details.join("\n")))
    };
    if files.is_empty() {
        return Ok(empty(
            "Empty intersection: no measured component files",
            &diagnostics,
        ));
    }
    let instructions = r#"Filter the measured files for this component. Inspect their actual content via source queries if necessary. Keep implementation headers and uncertain files, explaining uncertainty. Return {"decisions":[{"path":"absolute path","keep":true,"reason":"concrete reason"}]} with one entry per candidate."#;
    let mut decisions = Vec::new();
    let paths = files.into_iter().collect::<Vec<_>>();
    for group in paths.chunks(60) {
        let batch = tree.consult(
            model,
            instructions,
            json!({"stage":"filter","component":component,"candidates":group,"previews":tree.previews(group.iter())}),
            |reply| {
                let items: Vec<Decision> = serde_json::from_value(reply["decisions"].clone())?;
                let mut found = BTreeSet::new();
                for item in &items {
                    ensure!(
                        group.contains(&item.path),
                        "outside intersection: {}",
                        item.path.display()
                    );
                    ensure!(
                        found.insert(item.path.clone()),
                        "duplicate decision {}",
                        item.path.display()
                    );
                    ensure!(
                        !item.reason.trim().is_empty(),
                        "missing reason for {}",
                        item.path.display()
                    );
                }
                for path in group {
                    ensure!(
                        found.contains(path),
                        "missing decision for {}",
                        path.display()
                    );
                }
                Ok(items)
            },
        )?;
        decisions.extend(batch);
    }
    decisions.sort_by(|a, b| a.path.cmp(&b.path));
    let mut candidates = vec![];
    let mut retained = 0;
    let mut missed = 0;
    for decision in &decisions {
        if !decision.keep {
            diagnostics.push(format!(
                "Excluded {}: {}",
                decision.path.display(),
                decision.reason
            ));
            continue;
        }
        retained += 1;
        let data = &index.files[&decision.path];
        let weight = data.missed().len();
        missed += weight;
        if weight == 0 {
            diagnostics.push(format!("No uncovered lines: {}", decision.path.display()));
            continue;
        }
        let (functions, unassigned) = functions::assign(&decision.path, data)?;
        if !unassigned.is_empty() {
            diagnostics.push(format!(
                "{}: outside functions or ambiguous ownership: {unassigned:?}",
                decision.path.display()
            ));
        }
        if !functions.is_empty() {
            candidates.push(Candidate {
                path: decision.path.clone(),
                weight,
                functions: functions.into_iter().collect(),
                unassigned,
            });
        }
    }
    if candidates.is_empty() {
        let reason = if retained == 0 {
            "Filtering removed all candidates"
        } else if missed == 0 {
            "All measured component lines are covered or excluded"
        } else {
            "No uncovered lines attributable to a function"
        };
        return Ok(empty(reason, &diagnostics));
    }
    let seed = seed.unwrap_or_else(rand::random);
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let total = candidates.iter().map(|v| v.weight).sum();
    let file = &candidates[pick(candidates.iter().map(|v| v.weight), rng.gen_range(0..total))?];
    let total = file.functions.iter().map(|(_, lines)| lines.len()).sum();
    let i = pick(
        file.functions.iter().map(|(_, v)| v.len()),
        rng.gen_range(0..total),
    )?;
    let (definition, lines) = file
        .functions
        .get(i)
        .context("missing sampled definition")?
        .clone();
    Ok(Selected::Found(Box::new(Selection {
        path: file.path.clone(),
        definition,
        lines,
        candidates,
        decisions,
        diagnostics,
        seed,
        algorithm: "chacha8-two-draw-v1",
    })))
}

#[cfg(test)]
mod tests {
    use super::pick;
    #[test]
    fn cumulative_boundaries() {
        assert_eq!(pick([6, 2], 5).unwrap(), 0);
        assert_eq!(pick([6, 2], 6).unwrap(), 1);
        assert_eq!(pick([3, 2], 2).unwrap(), 0);
        assert_eq!(pick([3, 2], 3).unwrap(), 1);
    }
}
