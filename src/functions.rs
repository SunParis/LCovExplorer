//! Resolve physical source lines to function definitions.
use crate::coverage::{Definition, FileData};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tree_sitter::{Node, Parser};

fn identifier(node: Node<'_>, text: &[u8]) -> Option<String> {
    let mut item = node;
    while let Some(declarator) = item.child_by_field_name("declarator") {
        item = declarator;
    }
    item.utf8_text(text).ok().map(str::to_owned)
}

fn visit(node: Node<'_>, text: &[u8], scope: &str, sep: &str, defs: &mut Vec<Definition>) {
    let mut qualified = scope.to_owned();
    let kind = node.kind();
    if matches!(
        kind,
        "function_definition"
            | "class_definition"
            | "class_specifier"
            | "namespace_definition"
            | "struct_specifier"
            | "lambda_expression"
            | "lambda"
    ) {
        let name = node
            .child_by_field_name("name")
            .or_else(|| node.child_by_field_name("declarator"))
            .and_then(|n| identifier(n, text))
            .unwrap_or_else(|| {
                format!(
                    "<anonymous@{}:{}>",
                    node.start_position().row + 1,
                    node.start_position().column + 1
                )
            });
        qualified = if scope.is_empty() {
            name
        } else {
            format!("{scope}{sep}{name}")
        };
        if matches!(kind, "function_definition" | "lambda_expression" | "lambda")
            && !node.has_error()
        {
            let start = node.start_position();
            let end = node.end_position();
            defs.push(Definition {
                start: start.row + 1,
                column: start.column + 1,
                end: end.row + 1,
                end_column: end.column,
                name: qualified.clone(),
            });
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        visit(child, text, &qualified, sep, defs);
    }
}

fn parsed(path: &Path, source: &[u8]) -> Result<Vec<Definition>> {
    let (language, scope, sep) = match path.extension().and_then(|s| s.to_str()) {
        Some("py") => (
            tree_sitter_python::LANGUAGE,
            path.file_stem().and_then(|s| s.to_str()).unwrap_or(""),
            ".",
        ),
        Some("c" | "cc" | "cpp" | "cxx" | "hpp" | "h" | "hh" | "hxx" | "ipp" | "tpp" | "inl") => {
            (tree_sitter_cpp::LANGUAGE, "", "::")
        }
        _ => return Ok(Vec::new()),
    };
    let mut parser = Parser::new();
    parser.set_language(&language.into())?;
    let tree = parser
        .parse(source, None)
        .context("source parser returned no tree")?;
    let mut defs = vec![];
    visit(tree.root_node(), source, scope, sep, &mut defs);
    Ok(defs)
}

fn contains(outer: &Definition, inner: &Definition) -> bool {
    (outer.start, outer.column) <= (inner.start, inner.column)
        && (outer.end, outer.end_column) >= (inner.end, inner.end_column)
}

/// Missed physical lines grouped by their unique owning definition, in source order.
pub type AssignedLines = BTreeMap<Definition, Vec<usize>>;

/// Attributes missed lines using coverage symbols and available source syntax.
///
/// A unique enclosing symbol match takes precedence. Otherwise, the line belongs to
/// its unique innermost enclosing definition. The second result contains missed lines
/// outside all functions and those whose owner remains ambiguous.
pub fn assign(path: &Path, data: &FileData) -> Result<(AssignedLines, Vec<usize>)> {
    let definitions = parsed(path, &std::fs::read(path)?)?;
    let mut aliases = BTreeMap::new();
    let mut all: BTreeSet<_> = definitions.iter().cloned().collect();
    for symbol in &data.functions {
        // Template instantiations can have distinct symbols for the same source body.
        let matches: Vec<_> = definitions
            .iter()
            .filter(|d| d.start == symbol.start && d.end == symbol.end)
            .collect();
        let def = if matches.len() == 1 {
            matches[0].clone()
        } else if let Some(d) = matches
            .iter()
            .find(|d| d.column == symbol.column && symbol.column > 0)
        {
            (*d).clone()
        } else {
            symbol.clone()
        };
        aliases
            .entry(symbol.name.clone())
            .or_insert_with(BTreeSet::new)
            .insert(def.clone());
        all.insert(def);
    }
    let mut assigned = BTreeMap::new();
    let mut unassigned = vec![];
    for line in data.missed() {
        let enclosing: Vec<_> = all
            .iter()
            .filter(|d| d.start <= line && d.end >= line)
            .collect();
        let named: BTreeSet<_> = data.lines[&line]
            .iter()
            .filter_map(|o| o.symbol.as_ref())
            .filter_map(|name| aliases.get(name))
            .flatten()
            .filter(|d| d.start <= line && d.end >= line)
            .collect();
        let owner = if named.len() == 1 {
            named.first().copied()
        } else {
            let inner: Vec<_> = enclosing
                .iter()
                .copied()
                .filter(|d| {
                    !enclosing
                        .iter()
                        .any(|other| *other != *d && contains(d, other))
                })
                .collect();
            if inner.len() == 1 {
                Some(inner[0])
            } else {
                None
            }
        };
        if let Some(d) = owner {
            assigned
                .entry(d.clone())
                .or_insert_with(Vec::new)
                .push(line);
        } else {
            unassigned.push(line);
        }
    }
    Ok((assigned, unassigned))
}
