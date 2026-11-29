//! File-local facts for explicit statement tails in Python suites.

use ruff_python_ast::{
    Expr, Stmt,
    token::{TokenKind, Tokens},
    visitor::{self, Visitor},
};
use ruff_text_size::{Ranged, TextSize};
use serde::{Deserialize, Serialize};

use crate::{Lines, Location};

#[derive(Debug, Serialize, Deserialize)]
pub struct UnreachableTail {
    pub at: Location,
    pub after: Terminator,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Terminator {
    Return,
    Raise,
    Break,
    Continue,
}

impl Terminator {
    fn from_statement(statement: &Stmt) -> Option<Self> {
        Some(match statement {
            Stmt::Return(_) => Self::Return,
            Stmt::Raise(_) => Self::Raise,
            Stmt::Break(_) => Self::Break,
            Stmt::Continue(_) => Self::Continue,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Return => "return",
            Self::Raise => "raise",
            Self::Break => "break",
            Self::Continue => "continue",
        }
    }
}

pub(super) fn extract(body: &[Stmt], lines: &Lines, tokens: &Tokens) -> Vec<UnreachableTail> {
    let mut tails = Tails {
        lines,
        tokens,
        marker: None,
        items: Vec::new(),
    };
    tails.visit_body(body);
    tails
        .items
        .sort_by_key(|item| (item.at.line, item.at.column));
    tails.items
}

struct Tails<'a> {
    lines: &'a Lines,
    tokens: &'a Tokens,
    marker: Option<TextSize>,
    items: Vec<UnreachableTail>,
}

impl Tails<'_> {
    fn statement_start(&self, statement: &Stmt) -> TextSize {
        let (name, header) = match statement {
            Stmt::FunctionDef(function) if !function.decorator_list.is_empty() => (
                &function.name,
                if function.is_async {
                    TokenKind::Async
                } else {
                    TokenKind::Def
                },
            ),
            Stmt::ClassDef(class) if !class.decorator_list.is_empty() => {
                (&class.name, TokenKind::Class)
            }
            _ => return statement.start(),
        };
        // Ruff starts decorated definitions at their first decorator. Python's
        // AST and the compatibility rule locate them at the definition header.
        self.tokens
            .before(name.start())
            .iter()
            .rev()
            .find(|token| token.kind() == header)
            .map_or(statement.start(), Ranged::start)
    }
}

impl<'ast> Visitor<'ast> for Tails<'_> {
    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        let marker = match statement {
            Stmt::FunctionDef(function) => YieldMarker::find(&function.body),
            Stmt::ClassDef(_) => None,
            _ => self.marker,
        };
        let previous = std::mem::replace(&mut self.marker, marker);
        visitor::walk_stmt(self, statement);
        self.marker = previous;
    }

    fn visit_body(&mut self, statements: &'ast [Stmt]) {
        let mut tail = None;
        for statement in statements {
            if let Some(after) = tail {
                if matches!(statement, Stmt::Expr(expr) if Some(expr.value.start()) == self.marker)
                {
                    continue;
                }
                self.items.push(UnreachableTail {
                    at: self.lines.locate(self.statement_start(statement)),
                    after,
                });
                break;
            }
            tail = Terminator::from_statement(statement);
        }
        visitor::walk_body(self, statements);
    }
}

#[derive(Default)]
struct YieldMarker {
    count: usize,
    marker: Option<TextSize>,
    nested_scope: bool,
}

impl YieldMarker {
    fn find(body: &[Stmt]) -> Option<TextSize> {
        let mut marker = Self::default();
        marker.visit_body(body);
        if marker.count == 1 {
            marker.marker
        } else {
            None
        }
    }
}

impl<'ast> Visitor<'ast> for YieldMarker {
    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        let nested = matches!(statement, Stmt::FunctionDef(_) | Stmt::ClassDef(_));
        let previous = std::mem::replace(&mut self.nested_scope, nested);
        visitor::walk_stmt(self, statement);
        self.nested_scope = previous;
    }

    fn visit_body(&mut self, body: &'ast [Stmt]) {
        if !self.nested_scope {
            visitor::walk_body(self, body);
        }
    }

    fn visit_expr(&mut self, expression: &'ast Expr) {
        if self.count > 1 {
            return;
        }
        match expression {
            Expr::Yield(node) => {
                self.count += 1;
                if node
                    .value
                    .as_deref()
                    .is_none_or(|value| matches!(value, Expr::NoneLiteral(_)))
                {
                    self.marker = Some(node.start());
                }
            }
            Expr::YieldFrom(_) => self.count += 1,
            Expr::Lambda(node) => {
                if let Some(parameters) = &node.parameters {
                    self.visit_parameters(parameters);
                }
                return;
            }
            _ => {}
        }
        visitor::walk_expr(self, expression);
    }
}

#[cfg(test)]
mod tests {
    use crate::phase02::extract_with_project_wildcards;

    #[test]
    fn explicit_tails_keep_scope_and_skip_only_the_sole_generator_marker() {
        let source = "def marked():\n    return\n    yield\n\
                      def multiple():\n    yield 1\n    return\n    yield\n\
                      def branch(flag):\n    if flag:\n        return\n    print(1)\n\
                      def another():\n    return\n    yield None\n    print(1)\n    print(2)\n\
                      def raises():\n    raise ValueError()\n    print(3)\n";
        let facts = extract_with_project_wildcards(source).unwrap();
        let tails: Vec<_> = facts
            .unreachable_tails
            .iter()
            .map(|tail| (tail.at.line, tail.at.column, tail.after.as_str()))
            .collect();
        assert_eq!(
            tails,
            [(7, 5, "return"), (15, 5, "return"), (19, 5, "raise")]
        );
    }
}
