//! Reachability through the declared local Python import graph.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;

const ENTRY_FILES: &[&str] = &[
    "__main__.py",
    "manage.py",
    "wsgi.py",
    "asgi.py",
    "conftest.py",
    "setup.py",
    "fabfile.py",
    "tasks.py",
    "app.py",
    "main.py",
    "server.py",
    "cli.py",
];

#[derive(Default)]
#[cfg_attr(test, derive(serde::Deserialize), serde(default))]
pub(super) struct Inputs {
    pub(super) modules: BTreeMap<String, String>,
    pub(super) imports: BTreeMap<String, BTreeSet<String>>,
    pub(super) script_targets: BTreeSet<String>,
    pub(super) getattr_initializers: BTreeSet<String>,
    pub(super) dynamic_roots: BTreeSet<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct Summary {
    pub(super) entry_points: BTreeSet<String>,
    pub(super) disconnected_modules: BTreeSet<String>,
}

pub(super) struct Graph {
    pub(super) summary: Summary,
    #[cfg(test)]
    pub(super) imports: BTreeMap<String, BTreeSet<String>>,
}

pub(super) fn resolve_target<'a>(modules: &BTreeSet<&str>, mut target: &'a str) -> Option<&'a str> {
    while !target.is_empty() {
        if modules.contains(target) {
            return Some(target);
        }
        target = target.rsplit_once('.')?.0;
    }
    None
}

fn package_root(module: &str) -> &str {
    module.split_once('.').map_or(module, |(root, _)| root)
}

pub(super) fn analyze(inputs: &Inputs) -> Graph {
    let known: BTreeSet<_> = inputs
        .modules
        .values()
        .map(String::as_str)
        .filter(|module| !module.is_empty())
        .collect();
    let mut imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut entry_points = BTreeSet::new();
    let mut getattr_packages = BTreeSet::new();
    for (path, module) in &inputs.modules {
        if module.is_empty() {
            continue;
        }
        let name = Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if ENTRY_FILES.contains(&name)
            || name.starts_with("test_")
            || name.ends_with("_test.py")
            || name == "__init__.py" && !module.contains('.')
        {
            entry_points.insert(module.clone());
        }
        for target in inputs.imports.get(path).into_iter().flatten() {
            if let Some(resolved) = resolve_target(&known, target) {
                imports
                    .entry(module.clone())
                    .or_default()
                    .insert(resolved.to_owned());
            }
        }
        if name == "__init__.py" && inputs.getattr_initializers.contains(path) {
            getattr_packages.insert(module.as_str());
        }
    }
    for target in &inputs.script_targets {
        if let Some(module) = resolve_target(&known, target) {
            entry_points.insert(module.to_owned());
        }
    }

    let mut dynamic_groups = BTreeMap::<&str, Vec<&str>>::new();
    for &module in &known {
        let root = package_root(module);
        if inputs.dynamic_roots.contains(root) {
            dynamic_groups.entry(root).or_default().push(module);
        }
        if let Some((package, _)) = module.rsplit_once('.')
            && getattr_packages.contains(package)
        {
            imports
                .entry(package.to_owned())
                .or_default()
                .insert(module.to_owned());
        }
    }

    let mut pending: Vec<_> = entry_points.iter().map(String::as_str).collect();
    let mut reachable = BTreeSet::new();
    while let Some(module) = pending.pop() {
        if !reachable.insert(module) {
            continue;
        }
        pending.extend(
            imports
                .get(module)
                .into_iter()
                .flatten()
                .map(String::as_str),
        );
        if let Some(group) = dynamic_groups.remove(package_root(module)) {
            pending.extend(group);
        }
        let mut child = module;
        while let Some((parent, _)) = child.rsplit_once('.') {
            if getattr_packages.contains(parent) {
                pending.push(parent);
            }
            child = parent;
        }
    }
    let disconnected_modules = if entry_points.is_empty() {
        BTreeSet::new()
    } else {
        known
            .difference(&reachable)
            .map(|&module| module.to_owned())
            .collect()
    };
    Graph {
        summary: Summary {
            entry_points,
            disconnected_modules,
        },
        #[cfg(test)]
        imports,
    }
}
