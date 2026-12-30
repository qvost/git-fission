//! Hints for the search order. No syntax heuristic can certify a split.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use anyhow::{Context, Result};
use serde::Serialize;
use tree_sitter::{Node, Parser};
use tree_sitter_typescript::{LANGUAGE_TSX, LANGUAGE_TYPESCRIPT};

use crate::tree::{Builder, Selection};

#[derive(Default, Serialize)]
pub struct Groups {
    pub syntax: Vec<Selection>,
    pub dependencies: Vec<Selection>,
    pub files: Vec<Selection>,
    pub parsed: Vec<String>,
}

struct Components(Vec<usize>);

impl Components {
    fn new(n: usize) -> Self {
        Self((0..=n).collect())
    }

    fn root(&mut self, mut id: usize) -> usize {
        while self.0[id] != id {
            self.0[id] = self.0[self.0[id]];
            id = self.0[id];
        }
        id
    }

    fn link(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b)] = a.min(b);
    }

    fn groups(&mut self) -> Vec<Selection> {
        let mut groups = BTreeMap::<_, Selection>::new();
        for id in 1..self.0.len() {
            groups.entry(self.root(id)).or_default().insert(id);
        }
        groups.into_values().collect()
    }
}

#[derive(Default)]
struct Symbols {
    defined: BTreeMap<String, Selection>,
    used: BTreeMap<String, Selection>,
}

impl Symbols {
    fn visit(&mut self, node: Node, src: &[u8], unit: usize) -> Result<()> {
        if !matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "property_identifier"
                | "shorthand_property_identifier"
        ) {
            return Ok(());
        }
        let name = node.utf8_text(src)?;
        let declares = node.parent().is_some_and(|parent| {
            matches!(
                parent.kind(),
                "function_declaration"
                    | "variable_declarator"
                    | "class_declaration"
                    | "type_alias_declaration"
                    | "interface_declaration"
                    | "enum_declaration"
                    | "method_definition"
                    | "property_signature"
                    | "public_field_definition"
            ) && parent.child_by_field_name("name") == Some(node)
        });
        let map = if declares {
            &mut self.defined
        } else {
            &mut self.used
        };
        map.entry(name.to_owned()).or_default().insert(unit);
        Ok(())
    }

    fn resolve(self, components: &mut Components) {
        for (name, definitions) in self.defined {
            // Ambiguous names are poor hints. Skip them instead of joining
            // unrelated features that happen to use the same local name.
            if definitions.len() == 1
                && let Some(users) = self.used.get(&name)
            {
                for &id in users {
                    components.link(*definitions.first().unwrap(), id);
                }
            }
        }
    }
}

fn analyze(
    src: &[u8],
    tsx: bool,
    changes: &[(usize, Range<usize>)],
    components: &mut Components,
    symbols: &mut Symbols,
) -> Result<bool> {
    if src.len() > 2 * 1024 * 1024 || std::str::from_utf8(src).is_err() {
        return Ok(false);
    }
    let mut parser = Parser::new();
    let language = if tsx {
        LANGUAGE_TSX
    } else {
        LANGUAGE_TYPESCRIPT
    };
    parser.set_language(&language.into())?;
    let tree = parser
        .parse(src, None)
        .context("TypeScript parser interrupted")?;
    if tree.root_node().has_error() {
        return Ok(false);
    }
    let mut cursor = tree.walk();
    let mut first = 0;
    for statement in tree.root_node().named_children(&mut cursor) {
        while first < changes.len() && changes[first].1.end <= statement.start_byte() {
            first += 1;
        }
        let mut owner = None;
        for (id, range) in &changes[first..] {
            if range.start >= statement.end_byte() {
                break;
            }
            if range.is_empty() {
                continue;
            }
            if let Some(prior) = owner {
                components.link(prior, *id);
            }
            owner = Some(*id);
            let mut pending = vec![statement];
            while let Some(node) = pending.pop() {
                if node.end_byte() <= range.start || node.start_byte() >= range.end {
                    continue;
                }
                symbols.visit(node, src, *id)?;
                let mut children = node.walk();
                pending.extend(node.named_children(&mut children));
            }
        }
    }
    Ok(true)
}

impl Groups {
    pub fn infer(builder: &Builder) -> Result<Self> {
        let mut components = Components::new(builder.diff.unit_count);
        let mut groups = Self::default();
        let mut parsed = BTreeSet::new();
        let mut symbols = Symbols::default();
        for (file, text) in builder.diff.files.iter().zip(&builder.texts) {
            let ids: Selection = file.units.iter().map(|u| u.id).collect();
            groups.files.push(ids);
            let tsx = file.path.ends_with(".tsx");
            if !tsx
                && ![".ts", ".mts", ".cts"]
                    .iter()
                    .any(|ext| file.path.ends_with(ext))
            {
                continue;
            }
            for old in [false, true] {
                let mode = if old { &file.old_mode } else { &file.new_mode };
                if mode != "100644" && mode != "100755" {
                    continue;
                }
                let mut changes = Vec::new();
                let blob;
                let src = if let Some(text) = text {
                    for unit in &file.units {
                        let edit = unit.edit.as_ref().context("missing edit")?;
                        let range = if old {
                            edit.old.bytes(&text.old_offsets)?
                        } else {
                            edit.new.bytes(&text.new_offsets)?
                        };
                        if !range.is_empty() {
                            changes.push((unit.id, range));
                        }
                    }
                    if old { &text.old } else { &text.new }
                } else {
                    let oid = if old { &file.old_oid } else { &file.new_oid };
                    blob = builder.store.run(&["cat-file", "blob", oid])?;
                    changes.push((file.units[0].id, 0..blob.len()));
                    &blob
                };
                if !changes.is_empty()
                    && analyze(src, tsx, &changes, &mut components, &mut symbols)?
                {
                    parsed.insert(file.path.clone());
                }
            }
        }
        groups.parsed = parsed.into_iter().collect();
        groups.syntax = components.groups();
        symbols.resolve(&mut components);
        groups.dependencies = components.groups();
        Ok(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_by_statement_then_by_declaration_in_another_file() {
        let mut components = Components::new(4);
        let mut symbols = Symbols::default();
        let a = b"export const Banner = () => {\nconst x = getTitle()\nreturn <div>{x}</div>\n}\n";
        let b = b"export const getTitle = () => 'New'\nexport const unrelated = 'getTitle'";
        assert!(
            analyze(
                a,
                true,
                &[(1, 30..49), (2, 52..70)],
                &mut components,
                &mut symbols
            )
            .unwrap()
        );
        assert!(
            analyze(
                b,
                false,
                &[(3, 0..35), (4, 36..b.len())],
                &mut components,
                &mut symbols
            )
            .unwrap()
        );
        assert_eq!(components.groups()[0], Selection::from([1, 2]));
        symbols.resolve(&mut components);
        assert_eq!(
            components.groups(),
            [Selection::from([1, 2, 3]), Selection::from([4])]
        );
    }
}
