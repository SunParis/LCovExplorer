//! Validate source-backed explanations and render measured data as Markdown.
use crate::{
    contract,
    model::Model,
    project::Component,
    selection::Selection,
    source::{Reference, Source},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt::Write;

#[derive(Deserialize)]
struct Description {
    description: String,
    evidence: Vec<Reference>,
}
#[derive(Deserialize)]
struct Group {
    lines: Vec<usize>,
    behavior: String,
    suggested_input: String,
    evidence: Vec<Reference>,
}
#[derive(Deserialize)]
struct Explanation {
    project: Description,
    file: Description,
    function: Description,
    groups: Vec<Group>,
}

fn citations(refs: &[Reference]) -> String {
    refs.iter()
        .map(|r| format!("`{}:{}-{}`", r.path.display(), r.start, r.end))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Renders a Markdown report for a fixed selection using source-backed model explanations.
///
/// Each reply must satisfy the explanation schema and cite valid absolute source
/// ranges. The union of explained lines must exactly match the selected missed
/// lines. Corrections reuse the same selection and measurements.
pub fn generate(
    tree: &Source,
    model: &dyn Model,
    summary: &str,
    component: &Component,
    pick: &Selection,
    measured: &[String],
) -> Result<String> {
    let focus = Reference {
        path: pick.path.clone(),
        start: pick.definition.start,
        end: pick.definition.end,
    };
    let mut evidence = Vec::new();
    for loc in &component.locations {
        for r in &loc.evidence {
            evidence.push(json!({"location":r,"source":tree.excerpt(r)?}));
        }
    }
    let body = tree.excerpt(&focus)?;
    let total_lines = std::fs::read_to_string(&pick.path)?.lines().count();
    let nearby = tree.excerpt(&Reference {
        path: pick.path.clone(),
        start: focus.start.saturating_sub(30).max(1),
        end: focus.end.saturating_add(30).min(total_lines),
    })?;
    let citation = json!({"path": focus.path, "start": focus.start, "end": focus.end});
    let description = json!({"description": "<explain using source>", "evidence": [citation]});
    let shape = json!({
        "version": 1, "project": description, "file": description, "function": description,
        "groups": [{"lines": pick.lines, "behavior": "<explain behavior>",
                    "suggested_input": "<describe an input>", "evidence": [citation]}]
    });
    let context = json!({"stage":"report","response_shape":shape,"project":summary,"component":component.meaning,"evidence":evidence,"path":pick.path,"function":pick.definition,"body":body,"surrounding_source":nearby,"uncovered":pick.lines,"schema":serde_json::from_str::<Value>(contract::EXPLANATION)?});
    let prompt = "Explain the selected function in its project and file. Use the supplied evidence to answer directly when sufficient. If essential evidence is missing, request one source query per turn. For the final answer fill the response_shape with concise, concrete descriptions and relevant citations. Return exactly one JSON object matching the schema. Cite existing absolute paths and inclusive source ranges. Describe input/output, state and responsibility. For every measured uncovered line explain behavior and infer natural-language inputs, prerequisites and observable results. Separate mutually exclusive groups. Identify unknown upstream prerequisites when evidence is incomplete.";
    let explanation = tree
        .consult(model, prompt, context, |value| {
            contract::validate(contract::EXPLANATION, &value)?;
            let explanation: Explanation = serde_json::from_value(value)?;
            let expected: BTreeSet<_> = pick.lines.iter().copied().collect();
            let actual: BTreeSet<_> = explanation
                .groups
                .iter()
                .flat_map(|g| g.lines.iter().copied())
                .collect();
            ensure!(
                actual == expected,
                "uncovered line mismatch; missing {:?}, extra {:?}",
                expected.difference(&actual).collect::<Vec<_>>(),
                actual.difference(&expected).collect::<Vec<_>>()
            );
            for r in [
                &explanation.project,
                &explanation.file,
                &explanation.function,
            ]
            .into_iter()
            .flat_map(|d| &d.evidence)
            .chain(explanation.groups.iter().flat_map(|g| &g.evidence))
            {
                ensure!(
                    r.path.is_absolute(),
                    "citation must be absolute: {}",
                    r.path.display()
                );
                tree.excerpt(r)?;
            }
            Ok(explanation)
        })
        .context("report explanation")?;
    let mut out = String::new();
    writeln!(out, "# Coverage analysis\n")?;
    for (heading, location, description) in [
        ("Project overview", String::new(), &explanation.project),
        (
            "File responsibilities",
            format!("`{}`\n\n", pick.path.display()),
            &explanation.file,
        ),
        (
            "Function location and responsibilities",
            format!("`{}` at {}\n\n", pick.definition.name, citations(&[focus])),
            &explanation.function,
        ),
    ] {
        writeln!(
            out,
            "## {heading}\n\n{location}{}\n\n{}\n",
            description.description,
            citations(&description.evidence)
        )?;
    }
    writeln!(out, "## Uncovered lines\n\n{:?}\n", pick.lines)?;
    for (heading, is_input) in [
        ("Behavior of uncovered lines", false),
        ("Suggested inputs inferred from source", true),
    ] {
        writeln!(out, "## {heading}\n")?;
        for group in &explanation.groups {
            let text = if is_input {
                &group.suggested_input
            } else {
                &group.behavior
            };
            writeln!(
                out,
                "- Lines {:?}. {text} {} ",
                group.lines,
                citations(&group.evidence)
            )?;
        }
        writeln!(out)?;
    }
    writeln!(
        out,
        "## Measurement and sampling details\n\nSeed `{}`, algorithm `{}`.\n",
        pick.seed, pick.algorithm
    )?;
    for scope in measured {
        writeln!(out, "- {scope}")?;
    }
    for c in &pick.candidates {
        writeln!(
            out,
            "- File `{}` has weight {}.",
            c.path.display(),
            c.weight
        )?;
        for (f, lines) in &c.functions {
            writeln!(
                out,
                "    - `{}` (lines {}-{}) has weight {}.",
                f.name,
                f.start,
                f.end,
                lines.len()
            )?;
        }
    }
    for decision in &pick.decisions {
        writeln!(
            out,
            "- {} `{}`. {}",
            if decision.keep { "Kept" } else { "Excluded" },
            decision.path.display(),
            decision.reason
        )?;
    }
    for diagnostic in &pick.diagnostics {
        writeln!(out, "- {diagnostic}")?;
    }
    Ok(out)
}
