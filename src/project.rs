//! Component discovery and source-backed scope validation.
use crate::{
    model::Model,
    source::{Reference, Source},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;

/// One file or directory supporting the model's interpretation of a component.
#[derive(Serialize, Deserialize, Clone)]
pub struct Location {
    /// Canonical source path after discovery validation.
    pub path: PathBuf,
    /// Checked source references supporting inclusion of this location.
    pub evidence: Vec<Reference>,
}

/// One interpretation of the target, which can span multiple directories.
#[derive(Serialize, Deserialize, Clone)]
pub struct Component {
    /// Responsibility that ties the proposed locations together.
    pub meaning: String,
    /// Locations and citations that support this interpretation.
    pub locations: Vec<Location>,
    /// Deduplicated files expanded locally from the validated locations.
    #[serde(skip)]
    pub files: BTreeSet<PathBuf>,
}

/// Project context and the candidate interpretations supported by the source.
#[derive(Serialize, Deserialize)]
pub struct Discovery {
    /// Project purpose carried forward to the function explanation.
    pub project: String,
    /// Alternative interpretations. Multiple locations for one interpretation belong together.
    pub candidates: Vec<Component>,
    /// Search explanation required when the model finds no supported interpretation.
    #[serde(default)]
    pub diagnostic: String,
}

/// Locates the target using project files, checks citations, and expands component paths.
/// Distinct interpretations remain separate so the caller can resolve ambiguity.
pub fn discover(source: &Source, model: &dyn Model, target: &str) -> Result<Discovery> {
    let instructions = r#"Locate the requested component. Use supplied source excerpts and request more documentation, implementation or call sites as needed. Return {"project":"project purpose","candidates":[{"meaning":"component role","locations":[{"path":"absolute file or directory","evidence":[{"path":"absolute source file","start":1,"end":1}]}]}],"diagnostic":""}. Combine related paths into one candidate; separate candidates represent genuinely distinct interpretations. If no evidence supports the target return an empty array and describe the searches in diagnostic."#;
    let words = target
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .filter(|s| s.len() > 3)
        .collect::<Vec<_>>();
    let previews = source.previews(source.files.iter().filter(|path| {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        name.starts_with("readme")
            || name == "cmakelists.txt"
            || name == "cargo.toml"
            || words.iter().any(|term| name.contains(term))
    }));
    source.consult(
        model,
        instructions,
        json!({"stage":"discovery","target":target,"previews":previews}),
        |reply| {
            let mut discovery: Discovery = serde_json::from_value(reply)?;
            ensure!(
                !discovery.project.trim().is_empty(),
                "missing project purpose"
            );
            ensure!(
                !discovery.candidates.is_empty() || !discovery.diagnostic.trim().is_empty(),
                "missing search diagnostic"
            );
            for candidate in &mut discovery.candidates {
                ensure!(
                    !candidate.meaning.trim().is_empty() && !candidate.locations.is_empty(),
                    "missing component role or locations"
                );
                for location in &mut candidate.locations {
                    location.path = source.resolve(&location.path)?;
                    ensure!(!location.evidence.is_empty(), "missing location evidence");
                    for evidence in &mut location.evidence {
                        evidence.path = source.resolve(&evidence.path)?;
                        source.excerpt(evidence)?;
                    }
                    candidate.files.extend(
                        source
                            .files
                            .iter()
                            .filter(|p| p.starts_with(&location.path))
                            .cloned(),
                    );
                }
                ensure!(!candidate.files.is_empty(), "component contains no files");
            }
            Ok(discovery)
        },
    )
}
