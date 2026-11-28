//! Recognize standalone Cog import-and-call blocks in reStructuredText.

use skarmory_python::Location;
use skarmory_python::phase02::{Expression, ExpressionKind, Statement, StatementKind, extract};

const BEGIN: &str = ".. [[[cog";
const CLOSE: &str = ".. ]]]";
const END: &str = ".. [[[end]]]";

pub(super) struct Call {
    pub module: String,
    pub member: String,
    pub at: Location,
}

pub(super) fn calls(source: &str, limit: usize) -> Result<Vec<Call>, Location> {
    if !source.lines().any(|line| line.trim() == BEGIN) {
        return Ok(Vec::new());
    }
    let mut calls = Vec::new();
    let mut lines = source.lines().enumerate();
    while let Some((line, marker)) = lines.next() {
        if !marker.contains("[[[cog") && !marker.contains("[[[end]]]") {
            continue;
        }
        let indent = indentation(marker);
        let at = Location {
            line: line + 1,
            column: indent + 1,
        };
        if marker.trim() != BEGIN || !space_indented(marker) || calls.len() == limit {
            return Err(at);
        }
        let mut code = Vec::new();
        let mut closed = false;
        for (line, text) in lines.by_ref() {
            if is_closing_marker(text, CLOSE, indent) {
                closed = true;
                break;
            }
            if is_marker(text)
                || (!text.trim().is_empty()
                    && (indentation(text) <= indent || !space_indented(text)))
            {
                return Err(at);
            }
            if !text.trim().is_empty() {
                code.push((line, text));
                if code.len() > 2 {
                    return Err(at);
                }
            }
        }
        let Some(call) = closed.then(|| literal_call(&code)).flatten() else {
            return Err(at);
        };
        let mut ended = false;
        for (_, text) in lines.by_ref() {
            if is_closing_marker(text, END, indent) {
                ended = true;
                break;
            }
            if is_marker(text) {
                return Err(at);
            }
        }
        if !ended {
            return Err(at);
        }
        calls.push(call);
    }
    Ok(calls)
}

fn literal_call(code: &[(usize, &str)]) -> Option<Call> {
    let [(_, import), (called_at, call)] = code else {
        return None;
    };
    let indent = indentation(import);
    if indentation(call) != indent {
        return None;
    }
    let source = format!("{}\n{}\n", import.trim_start(), call.trim_start());
    let facts = extract(&source).ok()?;
    let [
        Statement {
            kind: StatementKind::Import(import),
            ..
        },
        Statement {
            kind:
                StatementKind::Evaluate(Expression {
                    kind:
                        ExpressionKind::Call {
                            function,
                            arguments,
                            keywords,
                        },
                    ..
                }),
            ..
        },
    ] = facts.body.as_slice()
    else {
        return None;
    };
    let member = import.member.clone()?;
    if import.level != 0
        || !skarmory_python::simple_name(&import.module)
        || !skarmory_python::simple_name(&member)
        || import.local.text == "cog"
        || function.at.line != 2
        || !matches!(&function.kind, ExpressionKind::Name(name) if name == &import.local.text)
        || !matches!(arguments.as_slice(), [Expression { kind: ExpressionKind::Name(name), .. }] if name == "cog")
        || !keywords.is_empty()
    {
        return None;
    }
    Some(Call {
        module: import.module.clone(),
        member,
        at: Location {
            line: called_at + 1,
            column: indent + function.at.column,
        },
    })
}

fn indentation(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

fn space_indented(text: &str) -> bool {
    text.as_bytes()[..indentation(text)]
        .iter()
        .all(|byte| *byte == b' ')
}

fn is_marker(text: &str) -> bool {
    text.contains("[[[cog") || text.contains("]]]")
}

fn is_closing_marker(text: &str, marker: &str, indent: usize) -> bool {
    text.trim() == marker && indentation(text) == indent && space_indented(text)
}
