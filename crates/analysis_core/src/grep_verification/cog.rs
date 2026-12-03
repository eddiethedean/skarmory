//! Recognize standalone Cog import-and-call blocks in reStructuredText.

use std::io::{self, BufReader, Read};
use std::iter::Peekable;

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

// Match the parser's trimmed opening line without buffering the document or
// requiring an ordinary reStructuredText file to fit the configuration budget.
pub(super) fn has_start_marker(reader: impl Read, reaches_eof: bool) -> io::Result<bool> {
    let mut bytes = BufReader::new(reader).bytes().peekable();
    let marker = BEGIN.as_bytes();
    let no_match = marker.len() + 1;
    let mut matched = 0;
    while let Some(byte) = bytes.next().transpose()? {
        if matches!(byte, b'\n' | b'\r') {
            if matched == marker.len() {
                return Ok(true);
            }
            matched = 0;
        } else if marker.get(matched) == Some(&byte) {
            matched += 1;
        } else if matched == 0 || matched == marker.len() {
            if !trim_space(byte, &mut bytes) {
                matched = no_match;
            }
        } else {
            matched = no_match;
        }
    }
    Ok(reaches_eof && matched == marker.len())
}

fn trim_space(byte: u8, bytes: &mut Peekable<impl Iterator<Item = io::Result<u8>>>) -> bool {
    let width = match byte {
        0..=127 => return char::from(byte).is_whitespace(),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return false,
    };
    let mut encoded = [byte; 4];
    for position in &mut encoded[1..width] {
        let Some(Ok(continuation)) = bytes.next_if(|value| matches!(value, Ok(0x80..=0xbf))) else {
            return false;
        };
        *position = continuation;
    }
    str::from_utf8(&encoded[..width]).is_ok_and(|text| text.chars().all(char::is_whitespace))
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

#[cfg(test)]
mod tests {
    use super::{BEGIN, has_start_marker};

    #[test]
    fn marker_probe_matches_the_parser_opening_line() {
        let buffered_prefix = "x".repeat(8188);
        for source in [
            "Verbatim `.. [[[cog` is part of this example.\n".to_owned(),
            ".. [[[cog inline code\n".to_owned(),
            ".. [[[cog".to_owned(),
            format!("{buffered_prefix}\r\n .. [[[cog\u{a0}\rbody"),
            "previous line\r\u{2003}.. [[[cog\nbody".to_owned(),
        ] {
            let expected = source.split(['\r', '\n']).any(|line| line.trim() == BEGIN);
            assert_eq!(has_start_marker(source.as_bytes(), true).unwrap(), expected);
        }
        assert!(!has_start_marker(BEGIN.as_bytes(), false).unwrap());
    }
}
