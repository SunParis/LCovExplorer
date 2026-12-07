use lcov_explorer::{
    collection::{Report, Task},
    config::{Mapping, Run, Toolchain},
    coverage::{self, State},
};
use serde_json::json;
use std::{fs, io::Write};
use tempfile::tempdir;

#[test]
fn reconciles_formats_and_rejects_invalid_measurements() {
    let work = tempdir().unwrap();
    let root = work.path().join("src");
    fs::create_dir(&root).unwrap();
    let path = root.join("code.py");
    fs::write(&path, "one\ntwo\nthree\nfour\nfive\n").unwrap();
    let mut tools = Toolchain::default();
    tools.source_map.push(Mapping {
        from: "/old".into(),
        to: root.join("other"),
    });
    tools.source_map.push(Mapping {
        from: "/old/tree".into(),
        to: root.clone(),
    });
    let run = Run {
        source: root.clone(),
        coverage: root.clone(),
        seed: None,
        target: "test".into(),
        work,
        tools,
    };
    let temp = run.work.path();
    let report = |name: &str, format: &str| Task {
        id: name.into(),
        reason: "test".into(),
        inputs: vec![],
        steps: vec![],
        report: Report {
            path: temp.join(name),
            format: format.into(),
        },
    };
    let lc = report("lc", "lcov");
    fs::write(&lc.report.path,"SF:/old/tree/code.py\nDA:3,1\nDA:5,0\nDA:4,0,bad\nDA:6,1\nend_of_record\nSF:/old/trees/code.py\nDA:1,0\nend_of_record\n").unwrap();
    let mut index = coverage::read(&run, &lc).unwrap();
    assert_eq!(index.files[&path].missed(), [5]);
    let diagnostics = format!("{:?}", index.diagnostics);
    for needle in [
        "checksum mismatch",
        "out of range",
        "missing or ambiguous",
        "assumed",
    ] {
        assert!(diagnostics.contains(needle));
    }
    let py = report("py", "coverage-py-json");
    fs::write(&py.report.path,json!({"files":{"code.py":{"executed_lines":[3],"missing_lines":[5],"excluded_lines":[4]}}}).to_string()).unwrap();
    let parsed = coverage::read(&run, &py).unwrap();
    assert_eq!(parsed.files[&path].missed(), [5]);
    assert_eq!(
        parsed.files[&path].lines[&4].first().unwrap().state,
        State::Excluded
    );
    assert_eq!(parsed.files[&path].lines[&3].first().unwrap().count, None);
    index.merge(parsed);
    let gc = report("gcc.gz", "gcov-json");
    let data = json!({"current_working_directory":root,"files":[{"file":"code.py","functions":[{"name":"pick","start_line":1,"end_line":5}],"lines":[{"line_number":3,"count":0},{"line_number":5,"count":0,"function_name":"pick"}]}]});
    let mut zipped = flate2::write::GzEncoder::new(
        fs::File::create(&gc.report.path).unwrap(),
        flate2::Compression::default(),
    );
    zipped.write_all(data.to_string().as_bytes()).unwrap();
    zipped.finish().unwrap();
    let parsed = coverage::read(&run, &gc).unwrap();
    assert_eq!(parsed.files[&path].missed(), [3, 5]);
    index.merge(parsed);
    index.merge(coverage::read(&run, &gc).unwrap());
    assert_eq!(index.files[&path].lines[&3].len(), 3);
    assert_eq!(index.files[&path].missed(), [5]);
    assert_eq!(index.files[&path].functions.first().unwrap().end, 5);
    assert!(!index.files[&path].lines.contains_key(&2));
    fs::write(&lc.report.path, "SF:code.py\nDA:1,0").unwrap();
    assert!(coverage::read(&run, &lc).is_err());
    fs::write(&lc.report.path, "SF:code.py\nDA:5,0\nend_of_record\n").unwrap();
    index.merge(coverage::read(&run, &lc).unwrap());
    assert_eq!(index.files[&path].missed(), [5]);
    let sub = root.join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("code.py"), "other").unwrap();
    let task = Task {
        report: Report {
            path: sub.join("saved.info"),
            format: "lcov".into(),
        },
        ..lc
    };
    fs::write(&task.report.path, "SF:code.py\nDA:1,0\nend_of_record\n").unwrap();
    let ambiguous = coverage::read(&run, &task).unwrap();
    assert!(ambiguous.files.is_empty());
    assert!(
        ambiguous
            .diagnostics
            .iter()
            .any(|s| s.contains("ambiguous"))
    );
}
