//! Default PyTorch allocation in a closed, named module initialization.

use super::*;

// These imports can be used during initialization of the reviewed CPU
// distribution. Standard-library providers must also be free of project
// shadows. Extensions and environment-specific overrides are outside the
// bounded initializer below.
const PROVIDER_ROOTS: &str = "astunparse backports_abc dill filelock fsspec functorch jinja2 \
    markupsafe monkeytype mpmath networkx numpy org packaging pickle5 pydot pynvml \
    setuptools sitecustomize sympy torch torchgen tqdm triton typing_extensions usercustomize";

pub(super) struct Startup {
    module: ScopeId,
    launcher: (ScopeId, Location),
    main_guard: [usize; 2],
    allocations: BTreeSet<[usize; 2]>,
}

impl Startup {
    pub(super) fn launcher_import(&self, graph: &Graph<'_>) -> Option<SymbolId> {
        let (scope, location) = self.launcher;
        graph
            .by_location
            .get(&(scope, location.line, location.column))
            .copied()
    }

    pub(super) fn is_main_guard(&self, scope: ScopeId, at: Location) -> bool {
        scope == self.module && position(at) == self.main_guard
    }

    pub(super) fn is_allocation(&self, module: ScopeId, at: Location) -> bool {
        module == self.module && self.allocations.contains(&position(at))
    }
}

impl Graph<'_> {
    pub(super) fn closed_tensor_startup(&self) -> Option<Startup> {
        if !self.full_phase03_sources || !self.terminal_proofs || self.files.len() != 2 {
            return None;
        }
        let project = self.discovery?;
        let (module, launcher) = (0..self.files.len()).find_map(|launcher| {
            let [statement] = self.scopes[launcher].body else {
                return None;
            };
            let import = ordinary_import(statement)?;
            let &module = self.modules.get(import.module.as_str())?;
            (module != launcher).then_some((module, (launcher, import.local.at)))
        })?;
        let statements = self.scopes[module].body;
        let guard_index = statements.iter().position(is_main_guard)?;
        let (declarations, rest) = statements.split_at(guard_index);
        let (guard, initializer) = rest.split_first()?;
        let StatementKind::If { otherwise, .. } = &guard.kind else {
            return None;
        };
        let [torch_import] = otherwise.as_slice() else {
            return None;
        };
        let torch = ordinary_import(torch_import)?;
        if torch.module != "torch" {
            return None;
        }

        let mut imports = BTreeMap::from([(torch.local.text.as_str(), torch.module.as_str())]);
        let mut statements = initializer.iter().peekable();
        while let Some(import) = statements
            .peek()
            .and_then(|statement| ordinary_import(statement))
        {
            if !matches!(import.module.as_str(), "json" | "os")
                || imports.insert(&import.local.text, &import.module).is_some()
            {
                return None;
            }
            statements.next();
        }

        let mut wrappers = BTreeMap::new();
        for statement in declarations {
            let StatementKind::Define(definition) = &statement.kind else {
                return None;
            };
            if !field_dispatch::plain_method(definition, 0)
                || !definition.annotations.is_empty()
                || definition.name.text.starts_with("__")
                || imports.contains_key(definition.name.text.as_str())
                || wrappers
                    .insert(
                        definition.name.text.as_str(),
                        wrapper_allocation(definition, &imports)?,
                    )
                    .is_some()
            {
                return None;
            }
        }
        let mut allocations = BTreeSet::new();
        for statement in statements {
            let StatementKind::Evaluate(Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            }) = &statement.kind
            else {
                return None;
            };
            let ExpressionKind::Name(name) = &function.kind else {
                return None;
            };
            if !arguments.is_empty() || !keywords.is_empty() {
                return None;
            }
            allocations.extend(wrappers.get(name.as_str())?.iter().copied());
        }
        if allocations.is_empty()
            || !self.files.iter().all(|file| {
                !file.is_package
                    && !file.module.starts_with("__")
                    && project.root_flat_module_unambiguous(&file.path, &file.module)
            })
            || !cog::CPYTHON_3_11_STDLIB
                .split_ascii_whitespace()
                .chain(PROVIDER_ROOTS.split_ascii_whitespace())
                .all(|provider| project.top_level_module_absent(provider))
        {
            return None;
        }

        // The launcher imports the module by name. Before the allocation, the
        // only reachable actions are the reviewed imports and nullary literal
        // wrappers. There are no user tensor modes, default-device changes,
        // input objects, callbacks, or module mutations in that initializer.
        Some(Startup {
            module,
            launcher,
            main_guard: position(guard.at),
            allocations,
        })
    }
}

fn ordinary_import(statement: &Statement) -> Option<&Import> {
    let StatementKind::Import(import) = &statement.kind else {
        return None;
    };
    (import.level == 0
        && import.member.is_none()
        && !import.wildcard_member
        && !import.local.text.starts_with("__"))
    .then_some(import)
}

fn is_main_guard(statement: &Statement) -> bool {
    let StatementKind::If { test, body, .. } = &statement.kind else {
        return false;
    };
    body.is_empty()
        && matches!(&test.kind, ExpressionKind::Compare { left, right, equal: true, identity: false }
            if matches!(&left.kind, ExpressionKind::Name(name) if name == "__name__")
                && matches!(&right.kind, ExpressionKind::Text(value) if value == "__main__"))
}

fn wrapper_allocation(
    definition: &Definition,
    imports: &BTreeMap<&str, &str>,
) -> Option<Option<[usize; 2]>> {
    let [
        Statement {
            kind: StatementKind::Return(Some(value)),
            ..
        },
    ] = body_without_docstring(definition)
    else {
        return None;
    };
    let ExpressionKind::Call {
        function,
        arguments,
        keywords,
    } = &value.kind
    else {
        return literal_json_value(value, 0).then_some(None);
    };
    let (ExpressionKind::Member(receiver, member), [argument]) =
        (&function.kind, arguments.as_slice())
    else {
        return None;
    };
    let ExpressionKind::Name(name) = &receiver.kind else {
        return None;
    };
    if !keywords.is_empty() {
        return None;
    }
    match (*imports.get(name.as_str())?, member.as_str()) {
        ("torch", "zeros") if matches!(argument.kind, ExpressionKind::Scalar(Some(0..=1024))) => {
            Some(Some(position(value.at)))
        }
        ("json", "dumps") if literal_json_value(argument, 0) => Some(None),
        _ => None,
    }
}
