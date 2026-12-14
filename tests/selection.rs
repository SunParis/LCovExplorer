use anyhow::Result;
use lcov_explorer::{
    coverage::{Definition, FileData, Index, Observation, State},
    functions,
    model::Model,
    project::Component,
    selection::{self, Selected},
    source::Source,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};
use tempfile::tempdir;

struct Filter(bool);
impl Model for Filter {
    fn request_once(&self, _: &str, data: &Value) -> Result<String> {
        Ok(json!({"decisions":data["candidates"].as_array().unwrap().iter().map(|p|json!({"path":p,"keep":self.0 && !p.as_str().unwrap().ends_with(".gen"),"reason":"implementation or generated file"})).collect::<Vec<_>>()}).to_string())
    }
}
fn file(path: &Path, lines: &[usize]) -> FileData {
    let mut data = FileData::default();
    for line in lines {
        data.lines.entry(*line).or_default().insert(Observation {
            state: State::Missed,
            count: Some(0),
            symbol: None,
            task: "fixture".into(),
            artifact: path.into(),
        });
    }
    data
}
#[test]
fn handles_ambiguous_lines_nested_functions_and_template_aliases() {
    let dir = tempdir().unwrap();
    let py = dir.path().join("cfg.py");
    fs::write(
        &py,
        "value=1\ndef outer():\n    def inner():\n        return 2\n    return inner()\n",
    )
    .unwrap();
    let (owned, outside) = functions::assign(&py, &file(&py, &[1, 4, 5])).unwrap();
    assert_eq!(outside, [1]);
    assert!(
        owned
            .iter()
            .any(|(f, lines)| f.name == "cfg.outer.inner" && lines == &[4])
    );
    let header = dir.path().join("cfg.hpp");
    fs::write(&header,"template<class T> inline int get(T x){\n    return x;\n}\nint get(){return 0;} int get(int x){return x;}\n").unwrap();
    let mut records = file(&header, &[2, 4]);
    for name in ["get<int>", "get<long>"] {
        records.functions.insert(Definition {
            start: 1,
            column: 1,
            end: 3,
            end_column: 1,
            name: name.into(),
        });
    }
    let (owned, outside) = functions::assign(&header, &records).unwrap();
    assert_eq!(outside, [4]);
    assert_eq!(owned.len(), 1);
    assert_eq!(owned.values().next().unwrap(), &[2]);
}
#[test]
fn filters_and_samples_reproducibly_and_distinguishes_empty_outcomes() {
    let dir = tempdir().unwrap();
    let paths = ["a.hpp", "b.py", "other.gen"].map(|name| dir.path().join(name));
    fs::write(&paths[0],"int value=1;\ninline int first(){\n    return 1;\n}\ninline int second(){\n    return 2;\n}\n").unwrap();
    fs::write(&paths[1], "def b():\n    return 3\n").unwrap();
    fs::write(&paths[2], "unused\n").unwrap();
    let tree = Source::open(dir.path(), &[]).unwrap();
    let component = Component {
        meaning: "settings".into(),
        locations: vec![],
        files: paths.clone().into_iter().collect(),
    };
    let mut index = Index::default();
    let select =
        |i: &Index, keep| selection::select(&tree, &Filter(keep), &component, i, Some(14)).unwrap();
    assert!(matches!(select(&index,true),Selected::Empty(s) if s.contains("intersection")));
    index.files.insert(paths[0].clone(), file(&paths[0], &[1]));
    assert!(matches!(select(&index,true),Selected::Empty(s) if s.contains("attributable")));
    assert!(matches!(select(&index,false),Selected::Empty(s) if s.contains("Filtering")));
    let mut covered = file(&paths[0], &[]);
    covered.lines.insert(
        2,
        BTreeSet::from([Observation {
            state: State::Covered,
            count: None,
            symbol: None,
            task: "x".into(),
            artifact: paths[0].clone(),
        }]),
    );
    index.files.insert(paths[0].clone(), covered);
    assert!(matches!(select(&index,true),Selected::Empty(s) if s.contains("covered")));
    for (path, lines) in paths
        .iter()
        .zip([vec![1, 2, 3, 4, 5, 6], vec![1, 2], vec![1]])
        .rev()
    {
        index.files.insert(path.clone(), file(path, &lines));
    }
    let Selected::Found(first) = select(&index, true) else {
        panic!()
    };
    let Selected::Found(second) = select(&index, true) else {
        panic!()
    };
    assert_eq!(first.path, second.path);
    assert_eq!(first.lines, second.lines);
    assert_eq!(
        first
            .candidates
            .iter()
            .map(|f| f.weight)
            .collect::<Vec<_>>(),
        [6, 2]
    );
    assert_eq!(
        first.candidates[0]
            .functions
            .iter()
            .map(|(_, v)| v.len())
            .collect::<Vec<_>>(),
        [3, 2]
    );
}

#[test]
fn rejects_missing_and_outside_filter_decisions() {
    struct Invalid(Value);
    impl Model for Invalid {
        fn request_once(&self, _: &str, _: &Value) -> Result<String> {
            Ok(self.0.to_string())
        }
    }
    let dir = tempdir().unwrap();
    let path = dir.path().join("code.py");
    fs::write(&path, "def f(): return 1").unwrap();
    let tree = Source::open(dir.path(), &[]).unwrap();
    let mut index = Index::default();
    index.files.insert(path.clone(), file(&path, &[1]));
    let component = Component {
        meaning: "code".into(),
        locations: vec![],
        files: BTreeSet::from([path]),
    };
    for (items, expected) in [
        (json!([]), "missing decision"),
        (
            json!([{"path":"/outside.py","keep":true,"reason":"external"}]),
            "outside intersection",
        ),
    ] {
        let model = Invalid(json!({"decisions":items}));
        let error = selection::select(&tree, &model, &component, &index, None)
            .err()
            .unwrap();
        assert!(error.to_string().contains(expected));
    }
}
