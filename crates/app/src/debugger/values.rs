//! What is inside of variables, as rows of a tree.

use debil_core::debug::{Hub, Variable, is_block};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// More is of no use in a list, and each one that is open costs a question.
const MOST: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Names it from one stop to the next.
    pub key: String,
    pub depth: usize,
    /// A group such as “Locals”, and not a variable.
    pub group: bool,
    pub open: bool,
    /// The value says what is wrong.
    pub wrong: bool,
    pub variable: Variable,
}

#[derive(Default)]
pub struct Found {
    pub rows: Vec<Row>,
    pub watched: Vec<Row>,
    pub error: Option<String>,
}

fn row(key: String, depth: usize, variable: Variable) -> Row {
    Row {
        key,
        depth,
        group: false,
        open: false,
        wrong: false,
        variable,
    }
}

/// Adds these and what is inside of the open ones below them.
async fn fill(
    hub: &Arc<Hub>,
    folder: &Path,
    open: &HashMap<String, bool>,
    first: Vec<Row>,
    rows: &mut Vec<Row>,
) {
    let mut left: Vec<Row> = first.into_iter().rev().collect();
    while let Some(mut next) = left.pop() {
        if rows.len() >= MOST {
            return;
        }
        next.open = next.variable.inside > 0 && open.get(&next.key).copied().unwrap_or(next.open);
        let (inside, depth, key) = (next.variable.inside, next.depth, next.key.clone());
        let is_open = next.open;
        rows.push(next);
        if !is_open {
            continue;
        }
        match hub.variables(folder, inside).await {
            Ok(found) if found.is_empty() => {
                let mut nothing = plain(format!("{key}/"), "nothing here");
                nothing.depth = depth + 1;
                rows.push(nothing);
            }
            Ok(found) => {
                let mut names = HashSet::new();
                let mut inner = Vec::new();
                for variable in found {
                    // Rust may have several of one name in one function.
                    let mut name = variable.name.clone();
                    while !names.insert(name.clone()) {
                        name.push('\'');
                    }
                    inner.push(row(format!("{key}/{name}"), depth + 1, variable));
                }
                left.extend(inner.into_iter().rev());
            }
            Err(error) => {
                let mut said = plain(format!("{key}/"), &format!("{error:#}"));
                said.depth = depth + 1;
                rows.push(said);
            }
        }
    }
}

fn plain(key: String, text: &str) -> Row {
    let variable = Variable {
        name: String::new(),
        value: text.into(),
        kind: String::new(),
        inside: 0,
        of: 0,
        path: None,
    };
    Row {
        wrong: true,
        ..row(key, 0, variable)
    }
}

/// `open` holds what a person opened or closed.
pub async fn read(
    hub: Arc<Hub>,
    folder: &Path,
    open: HashMap<String, bool>,
    expressions: Vec<String>,
) -> Found {
    let mut found = Found::default();
    match hub.scopes(folder).await {
        Ok(scopes) => {
            let mut local = true;
            let groups = scopes.into_iter().map(|(name, inside, slow)| {
                let shown = local;
                local &= is_block(&name);
                let variable = Variable {
                    name: name.clone(),
                    value: String::new(),
                    kind: String::new(),
                    inside,
                    of: 0,
                    path: None,
                };
                Row {
                    group: true,
                    open: !slow && shown,
                    ..row(name, 0, variable)
                }
            });
            let groups = groups.collect();
            fill(&hub, folder, &open, groups, &mut found.rows).await;
        }
        Err(error) => found.error = Some(format!("{error:#}")),
    }
    for text in expressions {
        let one = match hub.evaluate(folder, &text, false).await {
            Ok(variable) => row(format!("= {text}"), 0, variable),
            Err(error) => {
                let why = format!("{error:#}");
                let mut wrong = plain(format!("= {text}"), why.lines().last().unwrap_or(&why));
                wrong.variable.name = text;
                wrong
            }
        };
        fill(&hub, folder, &open, vec![one], &mut found.watched).await;
    }
    found
}

/// The values of the variables that the lines of a function name, up to the line where the
/// program stands. Lines are counted from 0, `at` from 1.
pub fn beside(text: &str, at: usize, local: &[(&str, &str)]) -> Vec<(usize, String)> {
    const FAR: usize = 80;
    let lines: Vec<&str> = text.lines().take(at).collect();
    let deep = |line: &str| line.len() - line.trim_start().len();
    let Some(last) = lines.last() else { return vec![] };
    let mut found = Vec::new();
    let mut edge = deep(last).max(1);
    for (row, line) in lines.iter().enumerate().rev().take(FAR) {
        let code = line.trim();
        if code.is_empty() {
            continue;
        }
        let mut names: Vec<&str> = Vec::new();
        let words = code.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
        let comment = ["#", "//", "/*", "*"].iter().any(|mark| code.starts_with(mark));
        for word in words.filter(|_| !comment) {
            if local.iter().any(|(name, _)| *name == word) && !names.contains(&word) {
                names.push(word);
            }
        }
        let said = names.iter().take(4).filter_map(|name| {
            let value = local.iter().find(|(other, _)| other == name)?.1;
            let value = value.lines().next().unwrap_or_default();
            let short: String = value.chars().take(48).collect();
            let more = if short.len() < value.len() { "…" } else { "" };
            let code = value.starts_with("<function") || value.starts_with("<module");
            (!code && !value.is_empty()).then(|| format!("{name} = {short}{more}"))
        });
        let said = said.collect::<Vec<_>>().join("   ");
        if !said.is_empty() {
            found.push((row, said));
        }
        // The head of the function is less deep than all below it.
        if deep(line) < edge {
            let heads = ["def ", "async def ", "fn ", "function ", "async function "];
            let head = code.strip_prefix("pub ").unwrap_or(code);
            if deep(line) == 0 || heads.iter().any(|word| head.starts_with(word)) {
                break;
            }
            edge = deep(line).max(1);
        }
    }
    found.reverse();
    found
}

/// The name under the pointer with all that is in front of it, such as `a.b` in `f(a.b.c)`.
pub fn expression_at(text: &str, offset: usize) -> Option<&str> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut begin = offset.min(text.len());
    while !text.is_char_boundary(begin) {
        begin -= 1;
    }
    let end = text[begin..].find(|c| !word(c)).map_or(text.len(), |at| begin + at);
    let start = |to: usize| {
        let before = text[..to].char_indices().rev();
        before.take_while(|(_, c)| word(*c)).last().map_or(to, |(at, _)| at)
    };
    begin = start(begin);
    if begin == end || text[begin..].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    while text[..begin].ends_with('.') {
        let before = start(begin - 1);
        if before == begin - 1 {
            // What a call or an index gives would have to be worked out again.
            return None;
        }
        begin = before;
    }
    Some(&text[begin..end])
}

#[cfg(test)]
mod tests {
    use super::{beside, expression_at};

    #[::core::prelude::v1::test]
    fn values_stand_beside_the_lines_that_name_them() {
        let text = "amount = 9\n\ndef total(parcels):\n    amount = 0\n    # amount\n    for weight in parcels:\n        amount = price(weight)\n    return amount\n";
        let local = [("amount", "7.3"), ("weight", "5"), ("price", "<function price>")];
        let at = |line| beside(text, line, &local);
        let said = |row, text: &str| (row, text.to_owned());
        assert_eq!(
            at(7),
            [said(3, "amount = 7.3"), said(5, "weight = 5"), said(6, "amount = 7.3   weight = 5")]
        );
        assert_eq!(at(1), [said(0, "amount = 7.3")]);
        assert!(at(0).is_empty() && beside("", 3, &local).is_empty());
        let long = "é".repeat(60);
        assert!(beside("x = 1", 1, &[("x", &long)])[0].1.ends_with("é…"));
    }

    #[::core::prelude::v1::test]
    fn finds_what_is_under_the_pointer() {
        let text = "x = f(self.items.count, 12)";
        let at = |word: &str| text.find(word).unwrap() + 1;
        assert_eq!(expression_at(text, 0), Some("x"));
        assert_eq!(expression_at(text, at("self")), Some("self"));
        assert_eq!(expression_at(text, at("items")), Some("self.items"));
        assert_eq!(expression_at(text, at("count")), Some("self.items.count"));
        assert_eq!(expression_at(text, at("12")), None);
        assert_eq!(expression_at(text, at("=")), None);
        assert_eq!(expression_at("f().x", 4), None);
        assert_eq!(expression_at("größe.maß", 9), Some("größe.maß"));
        assert_eq!(expression_at("", 0), None);
        assert_eq!(expression_at("ab", 9), Some("ab"));
    }
}
