use anyhow::Result;
use lcov_explorer::{
    coverage::Definition, model::Model, project::Component, report, selection::Selection,
    source::Source,
};
use serde_json::{Value, json};
use std::{fs, sync::Mutex};
use tempfile::tempdir;

struct Replies(Mutex<Vec<Value>>);
impl Model for Replies {
    fn request_once(&self, _: &str, d: &Value) -> Result<String> {
        assert_eq!(d["uncovered"], json!([7, 9]));
        assert!(d["body"].as_str().unwrap().contains("7         return"));
        let mut responses = self.0.lock().unwrap();
        Ok(if responses.len() == 1 {
            responses[0].clone()
        } else {
            responses.remove(0)
        }
        .to_string())
    }
}
#[test]
fn validates_explanations_and_retries_with_same_function() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("settings.py");
    fs::write(&path, include_str!("../docs/design/examples/settings.py")).unwrap();
    let source = Source::open(dir.path(), &[]).unwrap();
    let valid: Value = serde_json::from_str(
        &include_str!("../docs/design/examples/explanation.json")
            .replace("/work/editor/settings.py", path.to_str().unwrap()),
    )
    .unwrap();
    let pick = Selection {
        path,
        definition: Definition {
            name: "settings.resolve_theme".into(),
            start: 4,
            end: 10,
            column: 1,
            end_column: 16,
        },
        lines: vec![7, 9],
        candidates: vec![],
        decisions: vec![],
        diagnostics: vec![],
        seed: 7,
        algorithm: "example",
    };
    let component = Component {
        meaning: "editor settings".into(),
        locations: vec![],
        files: source.files.clone(),
    };
    let render = |responses| {
        report::generate(
            &source,
            &Replies(Mutex::new(responses)),
            "an editor",
            &component,
            &pick,
            &["Python settings".into()],
        )
    };
    let mut wrong = valid.clone();
    wrong["groups"][0]["lines"] = json!([6]);
    let out = render(vec![wrong.clone(), valid.clone()]).unwrap();
    let headings: Vec<_> = out
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .collect();
    assert_eq!(
        headings,
        [
            "Project overview",
            "File responsibilities",
            "Function location and responsibilities",
            "Uncovered lines",
            "Behavior of uncovered lines",
            "Suggested inputs inferred from source",
            "Measurement and sampling details",
        ]
    );
    for pattern in [
        "settings.resolve_theme",
        "settings.py:4-10",
        "display_options",
        "empty string",
        "font",
        "[7, 9]",
    ] {
        assert!(out.contains(pattern), "{pattern}");
    }
    let error = format!("{:#}", render(vec![wrong]).unwrap_err());
    assert!(error.contains("missing [7]") && error.contains("extra [6]"));
    let mut invalid = valid;
    invalid["groups"][0]["evidence"][0]["end"] = json!(500);
    assert!(format!("{:#}", render(vec![invalid]).unwrap_err()).contains("invalid source range"));
}
