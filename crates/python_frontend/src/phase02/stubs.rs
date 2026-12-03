use std::collections::BTreeSet;

use ruff_python_ast::{
    Expr, Stmt, UnaryOp,
    visitor::{self, Visitor},
};
use ruff_text_size::Ranged;

use super::MAX_NESTING;
use crate::Lines;

pub(super) fn declarations(body: &[Stmt], lines: &Lines) -> BTreeSet<[usize; 2]> {
    let mut visitor = Declarations {
        lines,
        positions: BTreeSet::new(),
    };
    visitor.suite(body);
    visitor.positions
}

struct Declarations<'a> {
    lines: &'a Lines,
    positions: BTreeSet<[usize; 2]>,
}

impl Declarations<'_> {
    fn suite(&mut self, body: &[Stmt]) -> bool {
        let mut declarations_only = true;
        for stmt in body {
            declarations_only &= self.statement(stmt);
        }
        declarations_only
    }

    fn statement(&mut self, stmt: &Stmt) -> bool {
        let declaration = match stmt {
            Stmt::AnnAssign(assign) => {
                matches!(assign.target.as_ref(), Expr::Name(_))
                    && assign.value.as_deref().is_none_or(declaration_value)
            }
            Stmt::Assign(assign) => {
                assign
                    .targets
                    .iter()
                    .all(|target| matches!(target, Expr::Name(_)))
                    && matches!(assign.value.as_ref(), Expr::EllipsisLiteral(_))
            }
            Stmt::FunctionDef(function) => {
                matches!(without_docstring(&function.body), [stmt] if ellipsis(stmt))
            }
            Stmt::ClassDef(class) => self.suite(without_docstring(&class.body)),
            Stmt::If(branch) => {
                let mut declarations_only = guard(&branch.test, 0);
                declarations_only &= self.suite(&branch.body);
                for clause in &branch.elif_else_clauses {
                    declarations_only &= clause.test.as_ref().is_none_or(|test| guard(test, 0));
                    declarations_only &= self.suite(&clause.body);
                }
                declarations_only
            }
            Stmt::Expr(_) => ellipsis(stmt),
            _ => {
                // Declarations can be nested in other suites, even though
                // those suites are not declaration-only class bodies.
                visitor::walk_stmt(self, stmt);
                false
            }
        };
        if declaration {
            let at = self.lines.locate(stmt.start());
            self.positions.insert([at.line, at.column]);
        }
        declaration
    }
}

impl Visitor<'_> for Declarations<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        self.statement(stmt);
    }

    fn visit_expr(&mut self, _: &Expr) {}
}

fn declaration_value(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::BooleanLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::EllipsisLiteral(_)
            | Expr::NoneLiteral(_)
            | Expr::NumberLiteral(_)
            | Expr::StringLiteral(_)
    ) || matches!(expr, Expr::UnaryOp(unary)
        if matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub)
            && matches!(unary.operand.as_ref(), Expr::NumberLiteral(_) | Expr::BooleanLiteral(_)))
}

fn without_docstring(body: &[Stmt]) -> &[Stmt] {
    match body {
        [Stmt::Expr(stmt), rest @ ..] if matches!(stmt.value.as_ref(), Expr::StringLiteral(_)) => {
            rest
        }
        _ => body,
    }
}

fn ellipsis(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Expr(stmt) if matches!(stmt.value.as_ref(), Expr::EllipsisLiteral(_)))
}

fn guard(expr: &Expr, depth: usize) -> bool {
    if depth >= MAX_NESTING {
        return false;
    }
    let next = |expr: &Expr| guard(expr, depth + 1);
    match expr {
        Expr::Name(_) => true,
        Expr::Attribute(expr) => next(&expr.value),
        Expr::Subscript(expr) => next(&expr.value) && next(&expr.slice),
        Expr::Slice(expr) => [&expr.lower, &expr.upper, &expr.step]
            .into_iter()
            .flatten()
            .all(|expr| next(expr)),
        Expr::List(expr) => expr.elts.iter().all(next),
        Expr::Tuple(expr) => expr.elts.iter().all(next),
        Expr::Compare(expr) => next(&expr.left) && expr.comparators.iter().all(next),
        Expr::BoolOp(expr) => expr.values.iter().all(next),
        Expr::UnaryOp(expr) => {
            matches!(expr.op, UnaryOp::Not | UnaryOp::UAdd | UnaryOp::USub) && next(&expr.operand)
        }
        _ => declaration_value(expr),
    }
}
