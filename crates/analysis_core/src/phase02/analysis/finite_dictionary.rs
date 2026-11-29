//! Prove ordered reads and writes on fresh dictionaries confined to a function.

use super::*;
use std::rc::Rc;

const MAX_STEPS: usize = 4_096;
const MAX_ITEMS: usize = 256;
const MAX_KEY_DEPTH: usize = 8;
const MAX_KEY_TEXT_BYTES: usize = 8_192;
const MAX_CALL_DEPTH: usize = 8;

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
enum Key<'a> {
    None,
    Integer(i64),
    Text(&'a str),
    Tuple(Rc<[Key<'a>]>),
}

#[derive(Clone, Copy)]
pub(super) enum Datum<'a> {
    Leaf(ScopeId, &'a Expression, Location),
    Table(usize),
    Closure(ScopeId),
    None,
    Unbound,
    TerminalCall,
}

#[derive(Default)]
pub(super) struct DictionaryProof<'a> {
    writes: BTreeSet<[usize; 2]>,
    reads: BTreeMap<usize, (Datum<'a>, Option<SymbolId>)>,
}

#[derive(Clone, Copy)]
struct LocalValue<'a> {
    datum: Datum<'a>,
    binding: SymbolId,
}

struct ProofBuilder<'graph, 'a> {
    graph: &'graph Graph<'a>,
    scope: ScopeId,
    names: BTreeMap<&'a str, LocalValue<'a>>,
    tables: Vec<BTreeMap<Key<'a>, Datum<'a>>>,
    tuple_keys: BTreeMap<usize, Rc<[Key<'a>]>>,
    proof: DictionaryProof<'a>,
    steps: usize,
    call_depth: usize,
    called: BTreeSet<ScopeId>,
}

impl<'a> Graph<'a> {
    fn dictionary_proof(&self, scope: ScopeId) -> Option<&DictionaryProof<'a>> {
        if !self.phase03 || !self.in_function(scope) {
            return None;
        }
        let local = &self.scopes[scope];
        local
            .dictionary_proof
            .get_or_init(|| ProofBuilder::prove(self, scope))
            .as_ref()
            .or_else(|| {
                let parent = local.parent?;
                self.dictionary_proof(parent)
            })
    }

    pub(super) fn proved_dictionary_write(&self, scope: ScopeId, at: Location) -> bool {
        self.dictionary_proof(scope)
            .is_some_and(|proof| proof.writes.contains(&position(at)))
    }

    pub(super) fn proved_dictionary_read(
        &self,
        scope: ScopeId,
        expression: &Expression,
    ) -> Option<(Datum<'a>, Option<SymbolId>)> {
        self.dictionary_proof(scope)?
            .reads
            .get(&expression_id(expression))
            .copied()
    }
}

impl<'a> ProofBuilder<'_, 'a> {
    fn charge(&mut self, amount: usize) -> Option<()> {
        self.steps += amount;
        (self.steps <= MAX_STEPS).then_some(())
    }

    fn prove(graph: &Graph<'a>, scope: ScopeId) -> Option<DictionaryProof<'a>> {
        let body = graph.scopes[scope].body;
        let mut remaining = MAX_STEPS;
        if !has_computed_write(body, &mut remaining, 0) {
            return None;
        }
        let mut proof = ProofBuilder {
            graph,
            scope,
            names: BTreeMap::new(),
            tables: Vec::new(),
            tuple_keys: BTreeMap::new(),
            proof: DictionaryProof::default(),
            steps: MAX_STEPS - remaining,
            call_depth: 0,
            called: BTreeSet::new(),
        };
        if matches!(proof.suite(body)?, Datum::Table(_) | Datum::Closure(_)) {
            return None;
        }
        Some(proof.proof)
    }

    fn suite(&mut self, body: &'a [Statement]) -> Option<Datum<'a>> {
        for (index, statement) in body.iter().enumerate() {
            self.charge(1)?;
            let at = statement.at;
            match &statement.kind {
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } => {
                    let [name] = names.as_slice() else {
                        return None;
                    };
                    let datum = self.expression(value, at, false)?;
                    self.bind(name, datum)?;
                }
                StatementKind::WriteDictionaryEntry {
                    mapping,
                    key,
                    value,
                } => {
                    self.write(mapping, Some(key), None, value.as_ref(), at)?;
                }
                StatementKind::WriteModuleEntry {
                    mapping,
                    module,
                    value,
                } => {
                    self.write(mapping, None, Some(module), value.as_ref(), at)?;
                }
                StatementKind::Define(definition)
                    if definition.kind == DefinitionKind::Function
                        && !definition.is_generator
                        && closures::passive_definition(definition) =>
                {
                    let id = self.graph.by_location.get(&(
                        self.scope,
                        definition.name.at.line,
                        definition.name.at.column,
                    ))?;
                    let Binding::Definition(_, child) = self.graph.symbols[*id].binding else {
                        return None;
                    };
                    self.bind(&definition.name, Datum::Closure(child))?;
                }
                StatementKind::Evaluate(expr) => {
                    self.expression(expr, at, false)?;
                }
                StatementKind::Return(value) if index + 1 == body.len() => {
                    return match value {
                        Some(value) => self.expression(value, at, self.call_depth == 0),
                        None => Some(Datum::None),
                    };
                }
                _ => return None,
            }
        }
        Some(Datum::None)
    }

    fn bind(&mut self, name: &'a Name, datum: Datum<'a>) -> Option<()> {
        let binding = *self
            .graph
            .by_location
            .get(&(self.scope, name.at.line, name.at.column))?;
        self.names.insert(&name.text, LocalValue { datum, binding });
        Some(())
    }

    fn read_name(&mut self, name: &str, expression: &Expression) -> Option<Datum<'a>> {
        let value = self.names.get(name)?;
        self.proof.reads.insert(
            expression_id(expression),
            (value.datum, Some(value.binding)),
        );
        Some(value.datum)
    }

    fn write(
        &mut self,
        mapping: &'a Expression,
        computed_key: Option<&'a Expression>,
        literal_key: Option<&'a str>,
        value: Option<&'a Expression>,
        at: Location,
    ) -> Option<()> {
        // Assignment evaluates the right hand side before the target and key.
        let value = match value {
            Some(value) => Some(self.expression(value, at, false)?),
            None => None,
        };
        let Datum::Table(table) = self.expression(mapping, at, false)? else {
            return None;
        };
        let key = match computed_key {
            Some(key) => self.key(key, at)?,
            None => Key::Text(literal_key?),
        };
        let entries = &mut self.tables[table];
        if let Some(value) = value {
            if entries.len() == MAX_ITEMS && !entries.contains_key(&key) {
                return None;
            }
            entries.insert(key, value);
        } else {
            entries.remove(&key)?;
        }
        self.proof.writes.insert(position(at));
        Some(())
    }

    fn key(&mut self, expression: &'a Expression, at: Location) -> Option<Key<'a>> {
        Some(match self.expression(expression, at, false)? {
            Datum::None => Key::None,
            Datum::Leaf(_, initializer, _) => match &initializer.kind {
                ExpressionKind::Text(text) if text.len() <= MAX_KEY_TEXT_BYTES => Key::Text(text),
                ExpressionKind::Scalar(Some(value)) => Key::Integer(*value),
                ExpressionKind::Bool(value) => Key::Integer(i64::from(*value)),
                ExpressionKind::Sequence { list: false, .. } => {
                    let key = Key::Tuple(self.tuple_keys.get(&expression_id(initializer))?.clone());
                    self.charge_key(&key, 0)?;
                    key
                }
                _ => return None,
            },
            _ => return None,
        })
    }

    fn charge_key(&mut self, key: &Key<'a>, depth: usize) -> Option<()> {
        if depth >= MAX_KEY_DEPTH {
            return None;
        }
        self.charge(1)?;
        // Shared tuples can expand during comparison, so charge every occurrence.
        if let Key::Tuple(items) = key {
            for item in items.iter() {
                self.charge_key(item, depth + 1)?;
            }
        }
        Some(())
    }

    fn expression(
        &mut self,
        expression: &'a Expression,
        at: Location,
        terminal: bool,
    ) -> Option<Datum<'a>> {
        self.charge(1)?;
        match &expression.kind {
            ExpressionKind::Name(name) => match self.read_name(name, expression) {
                Some(Datum::Unbound) => None,
                datum => Some(datum.unwrap_or(Datum::Leaf(self.scope, expression, at))),
            },
            ExpressionKind::Text(_) | ExpressionKind::Scalar(_) | ExpressionKind::Bool(_) => {
                Some(Datum::Leaf(self.scope, expression, at))
            }
            ExpressionKind::None => Some(Datum::None),
            ExpressionKind::Sequence { items, list: false } if items.len() <= MAX_ITEMS => {
                let keys = items
                    .iter()
                    .map(|item| self.key(item, at))
                    .collect::<Option<Vec<_>>>()?;
                self.tuple_keys
                    .insert(expression_id(expression), keys.into());
                Some(Datum::Leaf(self.scope, expression, at))
            }
            ExpressionKind::Dictionary(items) => {
                let (pairs, []) = items.as_chunks::<2>() else {
                    return None;
                };
                if pairs.len() > MAX_ITEMS {
                    return None;
                }
                let mut entries = BTreeMap::new();
                for [key, value] in pairs {
                    entries.insert(self.key(key, at)?, self.expression(value, at, false)?);
                }
                Some(self.table(entries))
            }
            ExpressionKind::Subscript { value, index } => {
                let Datum::Table(table) = self.expression(value, at, false)? else {
                    return None;
                };
                let key = self.key(index, at)?;
                let result = *self.tables[table].get(&key)?;
                self.proof
                    .reads
                    .insert(expression_id(expression), (result, None));
                Some(result)
            }
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if keywords.is_empty() => {
                if let ExpressionKind::Member(receiver, method) = &function.kind {
                    let Datum::Table(table) = self.expression(receiver, at, false)? else {
                        return None;
                    };
                    let result = match (method.as_str(), arguments.as_slice()) {
                        ("copy", []) => {
                            self.charge(self.tables[table].len())?;
                            self.table(self.tables[table].clone())
                        }
                        ("get", [key, fallback @ ..]) if fallback.len() <= 1 => {
                            let key = self.key(key, at)?;
                            // Python evaluates the default before looking up the key.
                            let default = match fallback.first() {
                                Some(value) => self.expression(value, at, false)?,
                                None => Datum::None,
                            };
                            self.tables[table].get(&key).copied().unwrap_or(default)
                        }
                        _ => return None,
                    };
                    self.proof
                        .reads
                        .insert(expression_id(expression), (result, None));
                    return Some(result);
                }
                let function = self.expression(function, at, false)?;
                if let Datum::Closure(child) = function {
                    let result = self.invoke(child, arguments, at)?;
                    self.proof
                        .reads
                        .insert(expression_id(expression), (result, None));
                    return Some(result);
                }
                if !terminal || !matches!(function, Datum::Leaf(..)) {
                    return None;
                }
                for argument in arguments {
                    if matches!(
                        self.expression(argument, at, false)?,
                        Datum::Table(_) | Datum::Closure(_)
                    ) {
                        return None;
                    }
                }
                Some(Datum::TerminalCall)
            }
            _ => None,
        }
    }

    fn table(&mut self, entries: BTreeMap<Key<'a>, Datum<'a>>) -> Datum<'a> {
        let id = self.tables.len();
        self.tables.push(entries);
        Datum::Table(id)
    }

    fn invoke(
        &mut self,
        child: ScopeId,
        arguments: &'a [Expression],
        at: Location,
    ) -> Option<Datum<'a>> {
        let scope = &self.graph.scopes[child];
        let Binding::Definition(definition, _) = self.graph.symbols[scope.owner?].binding else {
            return None;
        };
        // A body is interpreted at one exact call site. Repeated calls
        // would require call-context-specific read results for that body.
        if self.call_depth >= MAX_CALL_DEPTH
            || scope.parent != Some(self.scope)
            || !definition.simple_positional_parameters
            || arguments.len() != definition.parameters.len()
            || !self.called.insert(child)
        {
            return None;
        }
        let arguments = arguments
            .iter()
            .map(|arg| self.expression(arg, at, false))
            .collect::<Option<Vec<_>>>()?;
        self.charge(self.names.len() + scope.names.len() + arguments.len())?;
        let mut frame = self.names.clone();
        for (&name, ids) in &scope.names {
            frame.insert(
                name,
                LocalValue {
                    datum: Datum::Unbound,
                    binding: *ids.first()?,
                },
            );
        }
        let previous = std::mem::replace(&mut self.names, frame);
        let caller = std::mem::replace(&mut self.scope, child);
        for (param, value) in definition.parameters.iter().zip(arguments) {
            self.bind(param, value)?;
        }
        self.call_depth += 1;
        let result = self.suite(&definition.body);
        self.call_depth -= 1;
        self.scope = caller;
        self.names = previous;
        result
    }
}

fn expression_id(expression: &Expression) -> usize {
    // A call and its receiver can share a source location.
    std::ptr::from_ref(expression).addr()
}

fn has_computed_write(body: &[Statement], remaining: &mut usize, depth: usize) -> bool {
    depth < MAX_CALL_DEPTH
        && body.iter().any(|statement| {
            let Some(next) = remaining.checked_sub(1) else {
                return false;
            };
            *remaining = next;
            match &statement.kind {
                StatementKind::WriteDictionaryEntry { .. } => true,
                StatementKind::Define(definition) => {
                    has_computed_write(&definition.body, remaining, depth + 1)
                }
                _ => false,
            }
        })
}
