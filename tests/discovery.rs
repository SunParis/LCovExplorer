use anyhow::Result;
use lcov_explorer::{model::Model, project::discover, source::Source};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use tempfile::tempdir;

struct Replies(Mutex<Vec<Value>>);
impl Model for Replies {
    fn request_once(&self, _: &str, _: &Value) -> Result<String> {
        let mut items = self.0.lock().unwrap();
        Ok(if items.len() > 1 {
            items.remove(0)
        } else {
            items[0].clone()
        }
        .to_string())
    }
}
fn candidate(paths: &[&Path], evidence: &Path) -> Value {
    json!({"meaning":"load settings","locations":paths.iter().map(|p|json!({"path":p,"evidence":[{"path":evidence,"start":1,"end":1}]})).collect::<Vec<_>>()})
}

#[test]
fn resolves_overlapping_paths_and_alternative_interpretations() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for path in ["native/settings", "python/settings", "native/settings_old"] {
        fs::create_dir_all(root.join(path)).unwrap();
        fs::write(root.join(path).join("read.py"), "def load(): pass").unwrap();
    }
    let native = root.join("native/settings");
    let python = root.join("python/settings");
    let file = native.join("read.py");
    let source = Source::open(root, &[]).unwrap();
    let model = Replies(Mutex::new(vec![
        json!({"query":{"search":"load"}}),
        json!({"project":"editor","candidates":[candidate(&[&native,&file,&python],&file)]}),
    ]));
    let result = discover(&source, &model, "settings").unwrap();
    assert_eq!(result.candidates[0].files.len(), 2);
    assert_eq!(result.candidates[0].locations.len(), 3);
    let model = Replies(Mutex::new(vec![
        json!({"project":"editor","candidates":[candidate(&[&native],&file),candidate(&[&python],&file)]}),
    ]));
    let result = discover(&source, &model, "configuration").unwrap();
    assert_eq!(result.candidates.len(), 2);
    assert_eq!(result.candidates[0].files.len(), 1);
    for path in [root.join("missing"), root.parent().unwrap().to_owned()] {
        let model = Replies(Mutex::new(vec![
            json!({"project":"editor","candidates":[candidate(&[&path],&file)]}),
        ]));
        assert!(discover(&source, &model, "invalid").is_err());
    }
    let mut invalid = candidate(&[&file], &file);
    invalid["locations"][0]["evidence"][0]["end"] = json!(2);
    let model = Replies(Mutex::new(vec![
        json!({"project":"editor","candidates":[invalid]}),
    ]));
    assert!(discover(&source, &model, "invalid").is_err());
}
