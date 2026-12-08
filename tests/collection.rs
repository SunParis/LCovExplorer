use anyhow::Result;
use lcov_explorer::{
    collection,
    config::{Run, Toolchain},
    contract,
    model::Model,
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

struct Planner<F>(F);
impl<F: Fn(&Value) -> Value + Sync> Model for Planner<F> {
    fn ask(&self, _: &str, data: &Value) -> Result<String> {
        Ok((self.0)(data).to_string())
    }
}
fn run_fixture() -> Run {
    let work = tempdir().unwrap();
    let source = work.path().join("src");
    let coverage = work.path().join("data");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&coverage).unwrap();
    let mut tools = Toolchain::default();
    for name in ["llvm-profdata", "llvm-cov", "coverage", "lcov", "gcov"] {
        tools
            .tools
            .insert(name.into(), Path::new("/usr/bin").join(name));
    }
    Run {
        source,
        coverage,
        tools,
        work,
        target: "settings".into(),
        seed: Some(4),
    }
}
fn invoke(cwd: &Path, tool: &str, args: &[&str]) {
    assert!(
        Command::new(tool)
            .current_dir(cwd)
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}
#[test]
fn collection_contract_and_repair() {
    let run = run_fixture();
    let info = run.coverage.join("saved.info");
    fs::write(&info, "SF:file\nDA:1,0\nend_of_record\n").unwrap();
    let orphan = run.coverage.join("orphan.gcda");
    fs::write(&orphan, []).unwrap();
    let task = json!({"id":"first","reason":"precomputed","inputs":[info],"steps":[],"report":{"path":info,"format":"lcov"}});
    let model = Planner(|d: &Value| {
        let mut broken = task.clone();
        broken["id"] = json!("second");
        broken["inputs"] = json!([info, orphan]);
        broken["steps"] = json!([{"tool":"unknown","argv":[],"cwd":d["workspace"]}]);
        broken["report"]["path"] = json!(format!("{}/out", d["workspace"].as_str().unwrap()));
        if d.get("failed_task").is_some() {
            let mut fixed = task.clone();
            fixed["id"] = json!("second");
            json!({
                "unsupported": ["orphan.gcda has no matching notes"],
                "plan": {"version": 1, "tasks": [fixed]},
            })
        } else {
            json!({"version":1,"tasks":[task,broken]})
        }
    });
    let collected =
        collection::collect(&run, &model, |t| Ok(fs::read_to_string(&t.report.path)?)).unwrap();
    assert_eq!(collected.tasks.len(), 2);
    assert_eq!(collected.diagnostics, ["orphan.gcda has no matching notes"]);
    let mut invalid: Value =
        serde_json::from_str(include_str!("../docs/design/examples/collection-plan.json")).unwrap();
    invalid["tasks"][0]["steps"][0]["argv"] = json!("merge");
    assert!(contract::validate(contract::PLAN, &invalid).is_err());
    let dup = Planner(|_: &Value| json!({"version":1,"tasks":[task,task]}));
    assert!(collection::collect(&run, &dup, |_| Ok(())).is_err());
    let unsupported = Planner(
        |_: &Value| json!({"plan":null,"unsupported":["missing coverage mapping; only percentages available"]}),
    );
    assert!(
        collection::collect(&run, &unsupported, |_| Ok(()))
            .err()
            .unwrap()
            .to_string()
            .contains("percentages")
    );
}

#[test]
fn parser_error_repairs_the_report_using_the_same_artifact_inventory() {
    let mut run = run_fixture();
    run.tools.tools.clear();
    let build = run.work.path().join("build");
    fs::create_dir(&build).unwrap();
    let note = build.join("item.gcno");
    fs::write(&note, []).unwrap();
    run.tools.build.directory = Some(build.clone());

    let broken = run.coverage.join("broken.info");
    let valid = run.coverage.join("valid.info");
    fs::write(&broken, "SF:item.c\n").unwrap();
    fs::write(&valid, "SF:item.c\nDA:1,0\nend_of_record\n").unwrap();
    let source = run.source.join("item.c");
    fs::write(&source, "int item;\n").unwrap();

    let planner = Planner(|context: &Value| {
        assert_eq!(context["build"], json!(build));
        assert_eq!(context["notes"], json!([note]));
        let artifacts = context["artifacts"].as_array().unwrap();
        assert!(artifacts.contains(&json!(broken)) && artifacts.contains(&json!(valid)));
        let report = if let Some(failed) = context.get("failed_task") {
            assert_eq!(failed["report"]["path"], json!(broken));
            assert!(context["error"].as_str().unwrap().contains("incomplete"));
            &valid
        } else {
            &broken
        };
        json!({"version": 1, "tasks": [{
            "id": "import",
            "reason": "Import the saved line report.",
            "inputs": [report],
            "steps": [],
            "report": {"path": report, "format": "lcov"},
        }]})
    });
    let result = collection::collect(&run, &planner, |task| {
        lcov_explorer::coverage::read(&run, task)
    })
    .unwrap();
    assert!(result.diagnostics.is_empty());
    assert_eq!(result.tasks.len(), 1);
    let (task, index) = &result.tasks[0];
    assert_eq!(task.report.path, valid);
    assert_eq!(index.files[&source].missed(), [1]);
}

#[test]
fn real_mixed_reports_and_gcc_zero_baseline() {
    let run = run_fixture();
    let bin = run.source.join("settings-test");
    fs::write(
        run.source.join("settings.c"),
        "int main(int n,char **v){\n if(n>1)\n  return 1;\n return 0;\n}\n",
    )
    .unwrap();
    invoke(
        &run.source,
        "clang",
        &[
            "-fprofile-instr-generate",
            "-fcoverage-mapping",
            "settings.c",
            "-o",
            "settings-test",
        ],
    );
    assert!(
        Command::new(&bin)
            .env("LLVM_PROFILE_FILE", run.coverage.join("native.profraw"))
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        run.source.join("settings.py"),
        include_str!("../docs/design/examples/settings.py"),
    )
    .unwrap();
    fs::write(
        run.source.join("test_settings.py"),
        "import settings\nsettings.display_options({'theme':'dark'})",
    )
    .unwrap();
    invoke(
        &run.source,
        "coverage",
        &[
            "run",
            "--data-file",
            run.coverage.join(".coverage").to_str().unwrap(),
            "test_settings.py",
        ],
    );
    fs::write(run.source.join("unused.c"), "int unused(void){ return 1; }").unwrap();
    invoke(
        &run.source,
        "gcc",
        &[
            "--coverage",
            "-c",
            "unused.c",
            "-o",
            run.coverage.join("unused.o").to_str().unwrap(),
        ],
    );
    let planner = Planner(|d: &Value| {
        let workspace = d["workspace"].as_str().unwrap();
        let example = include_str!("../docs/design/examples/collection-plan.json")
            .replace("/tmp/lcovx-example", workspace)
            .replace("/build/editor/settings-test", bin.to_str().unwrap())
            .replace("/data/editor-tests", run.coverage.to_str().unwrap())
            .replace("/work/editor", run.source.to_str().unwrap());
        let mut plan: Value = serde_json::from_str(&example).unwrap();
        let out = format!("{workspace}/gcc.info");
        plan["tasks"].as_array_mut().unwrap().push(json!({"id":"gcc","reason":"baseline","inputs":[run.coverage.join("unused.gcno")],"steps":[{"tool":"lcov","argv":["--capture","--all","--directory",run.coverage,"--output-file",out],"cwd":run.source}],"report":{"path":out,"format":"lcov"}}));
        plan
    });
    let c = collection::collect(&run, &planner, |task| {
        Ok(fs::read_to_string(&task.report.path)?)
    })
    .unwrap();
    assert_eq!(c.tasks.len(), 3, "{:?}", c.diagnostics);
    assert!(c.tasks[0].1.contains("DA:3,0"));
    let python: Value = serde_json::from_str(&c.tasks[1].1).unwrap();
    assert_eq!(
        python["files"]["settings.py"]["missing_lines"],
        json!([7, 9])
    );
    assert!(c.tasks[2].1.contains("DA:1,0"));
}

#[test]
fn rejects_collisions_and_preserves_success_after_failed_repair() {
    let run = run_fixture();
    let info = run.coverage.join("saved.info");
    fs::write(&info, "TN:\n").unwrap();
    let saved = json!({"id":"ok","reason":"import","inputs":[info],"steps":[],"report":{"path":info,"format":"lcov"}});
    let broken = |id: &str, d: &Value| {
        let out = format!("{}/out", d["workspace"].as_str().unwrap());
        json!({"id":id,"reason":"orphan counter","inputs":[run.coverage.join("orphan.gcda")],"steps":[{"tool":"lcov","argv":[],"cwd":run.source}],"report":{"path":out,"format":"lcov"}})
    };
    let conflict = Planner(|d: &Value| json!({"version":1,"tasks":[broken("a",d),broken("b",d)]}));
    assert!(
        collection::collect(&run, &conflict, |_| Ok(()))
            .err()
            .unwrap()
            .to_string()
            .contains("conflicting output")
    );
    let partial = Planner(|d: &Value| {
        if d.get("failed_task").is_some() {
            json!({"unsupported":["missing matching gcno mapping for orphan.gcda"],"plan":null})
        } else {
            json!({"version":1,"tasks":[saved,broken("orphan",d)]})
        }
    });
    let results = collection::collect(&run, &partial, |_| Ok(())).unwrap();
    assert_eq!(results.tasks.len(), 1);
    assert!(
        results
            .diagnostics
            .join("")
            .contains("missing matching gcno")
    );
}

#[test]
fn repairs_distinct_failures_in_fresh_workspaces_without_replaying_success() {
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    let mut run = run_fixture();
    run.tools.tools.clear();
    let input = run.coverage.join("data.info");
    fs::write(&input, "saved report").unwrap();
    let workspaces = Mutex::new(BTreeSet::new());
    let planner = Planner(|d: &Value| {
        assert!(
            workspaces
                .lock()
                .unwrap()
                .insert(d["workspace"].as_str().unwrap().to_owned())
        );
        let task = |id: &str| {
            json!({
                "id": id, "reason": "import", "inputs": [input], "steps": [],
                "report": {"path": input, "format": "lcov"}
            })
        };
        match d["history"].as_array().map_or(0, Vec::len) {
            0 => json!({"version": 1, "tasks": [task("other"), task("recover")]}),
            1 => {
                assert!(d["error"].as_str().unwrap().contains("failed to parse"));
                json!({"version": 1, "tasks": [task("wrong-id")]})
            }
            2 => {
                assert!(d["error"].as_str().unwrap().contains("retain task ID"));
                assert!(d["rejected_reply"].as_str().unwrap().contains("wrong-id"));
                json!({"version": 1, "tasks": [task("recover")]})
            }
            _ => panic!("unexpected repair"),
        }
    });
    let calls = Mutex::new(Vec::new());
    let result = collection::collect(&run, &planner, |task| {
        let mut calls = calls.lock().unwrap();
        calls.push(task.id.clone());
        anyhow::ensure!(calls.len() != 2, "failed to parse report");
        Ok(())
    })
    .unwrap();
    assert_eq!(*calls.lock().unwrap(), ["other", "recover", "recover"]);
    assert_eq!(result.tasks.len(), 2);
    assert!(result.diagnostics.is_empty());
}
