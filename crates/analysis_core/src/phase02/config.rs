use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use globset::{GlobBuilder, GlobMatcher};
use serde::{Deserialize, Serialize};
use time::{Date, Month, OffsetDateTime};

use super::{ConfigError, Finding, Options};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_CONFIG_LAYERS: usize = 64;
pub(super) const CONFIGURED_ENTRYPOINT: &str = "configured_entrypoint";
const DEFAULT_ENTRYPOINT_REASON: &str = "configured dead-code entrypoint";
const GLOB_METACHARACTERS: [char; 3] = ['*', '?', '['];
const DEFAULT_EXCLUDES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
    ".mypy_cache",
    ".pytest_cache",
    "build",
    "dist",
    ".tox",
    "htmlcov",
    ".coverage",
    "vendor",
    ".next",
    ".nuxt",
    ".turbo",
    ".idea",
    ".vscode",
];

pub(super) struct Config {
    pub(super) entrypoints: Vec<Entrypoint>,
    pub(super) fastapi_router_mode: FastapiRouterMode,
    pub(super) confidence: u8,
    pub(super) quality_enabled: bool,
    pub(super) gate: Gate,
    pub(super) sources: Vec<String>,
    pub(super) selection: Selection,
    pub(super) warnings: Vec<String>,
    digests: Vec<blake3::Hash>,
    path_rules: PathRules,
    date: Date,
}

pub(crate) struct Selection {
    exclude: Vec<Pattern>,
    include: Vec<Pattern>,
    keep_generated: Vec<Pattern>,
    defaults: bool,
    include_generated: bool,
}

#[derive(Clone)]
struct Pattern {
    text: String,
    matcher: GlobMatcher,
    root_matcher: Option<GlobMatcher>,
    anchored: bool,
}

impl Pattern {
    fn new(pattern: &str) -> Result<Self, ConfigError> {
        Self::from_normalized(pattern.replace('\\', "/"))
    }

    fn from_normalized(text: String) -> Result<Self, ConfigError> {
        if text.is_empty() {
            return Err(ConfigError::new("empty configuration pattern"));
        }
        let matcher = Self::compile(&text)?;
        Ok(Self {
            text,
            matcher,
            root_matcher: None,
            anchored: false,
        })
    }

    fn compile(pattern: &str) -> Result<GlobMatcher, ConfigError> {
        GlobBuilder::new(&translate_glob(pattern))
            .case_insensitive(cfg!(windows))
            .literal_separator(false)
            .backslash_escape(false)
            .build()
            .map(|glob| glob.compile_matcher())
            .map_err(|error| ConfigError::new(format!("invalid pattern {pattern:?}: {error}")))
    }

    fn new_selection(text: String) -> Result<Self, ConfigError> {
        let mut pattern = Self::from_normalized(text)?;
        // A leading recursive component can match zero directories.
        pattern.root_matcher = pattern
            .text
            .strip_prefix("**/")
            .map(Self::compile)
            .transpose()?;
        Ok(pattern)
    }

    fn selection(value: &str, input: &Path) -> Result<Self, ConfigError> {
        let path = Path::new(value);
        if !path.is_absolute() {
            let text = value.replace('\\', "/");
            let normalized = text.trim_start_matches("./").trim_end_matches('/');
            return Self::new_selection(if normalized.is_empty() {
                text
            } else {
                normalized.to_owned()
            });
        }
        let mut text = value.replace('\\', "/");
        if let Ok(root) = fs::canonicalize(input) {
            let root = if root.is_file() {
                root.parent().unwrap_or(&root)
            } else {
                &root
            };
            if let Some(relative) = rebase_absolute_pattern(path, root) {
                text = relative;
            }
        }
        let mut pattern = Self::new_selection(text)?;
        // Absolute patterns match only their rebased location in the project.
        pattern.anchored = true;
        Ok(pattern)
    }

    fn matches(&self, value: &str) -> bool {
        self.matcher.is_match(value)
    }

    fn path_matches(&self, value: &str) -> bool {
        self.matches(value)
            || (!self.text.contains('/') && value.split('/').any(|part| self.matches(part)))
            || value.ends_with(&self.text)
    }

    fn selection_matches(&self, value: &str) -> bool {
        if self.matches(value)
            || self
                .root_matcher
                .as_ref()
                .is_some_and(|matcher| matcher.is_match(value))
        {
            return true;
        }
        if self.anchored {
            return false;
        }
        if !self.text.contains('/') {
            return value.split('/').any(|part| self.matches(part));
        }
        !self.has_glob()
            && value
                .match_indices('/')
                .any(|(end, _)| self.matches(&value[end + 1..]))
    }

    fn selection_matches_ancestor(&self, value: &str) -> bool {
        self.selection_matches(value)
            || value
                .match_indices('/')
                .any(|(end, _)| self.selection_matches(&value[..end]))
    }

    fn has_glob(&self) -> bool {
        self.text.contains(GLOB_METACHARACTERS)
    }
}

fn rebase_absolute_pattern(path: &Path, root: &Path) -> Option<String> {
    // Existing paths can contain glob characters in their directory names.
    let resolved = match path.canonicalize() {
        Ok(resolved) => resolved,
        Err(_) => {
            if let Some(pattern) = rebase_absolute_glob(path, root) {
                return Some(pattern);
            }
            path.to_owned()
        }
    };
    let relative = resolved.strip_prefix(root).ok()?;
    (!relative.as_os_str().is_empty()).then(|| relative.to_string_lossy().replace('\\', "/"))
}

fn rebase_absolute_glob(path: &Path, root: &Path) -> Option<String> {
    let literal_prefix: PathBuf = path
        .components()
        .take_while(|component| {
            !matches!(component, Component::Normal(name) if name.to_string_lossy().contains(GLOB_METACHARACTERS))
        })
        .collect();
    let suffix = path.strip_prefix(&literal_prefix).ok()?;
    if suffix.as_os_str().is_empty() {
        return None;
    }

    let resolved = literal_prefix.canonicalize().unwrap_or(literal_prefix);
    let relative = resolved.strip_prefix(root).ok()?;
    // Keep metacharacters in filesystem names literal after resolving aliases.
    let mut pattern = String::new();
    for character in relative.to_string_lossy().chars() {
        match character {
            '*' | '?' | '[' | ']' => {
                pattern.push('[');
                pattern.push(character);
                pattern.push(']');
            }
            '\\' if cfg!(windows) => pattern.push('/'),
            _ => pattern.push(character),
        }
    }
    if !pattern.is_empty() {
        pattern.push('/');
    }
    pattern.push_str(&suffix.to_string_lossy().replace('\\', "/"));
    Some(pattern)
}

fn translate_glob(pattern: &str) -> String {
    // fnmatch treats braces as literals and does not give runs of stars a
    // different meaning when a wildcard can already match a separator.
    let mut translated = String::new();
    let mut star = false;
    for character in pattern.chars() {
        match character {
            '*' if star => continue,
            '{' => translated.push_str("[{]"),
            '}' => translated.push_str("[}]"),
            _ => translated.push(character),
        }
        star = character == '*';
    }
    translated
}

impl Selection {
    pub(crate) fn explicitly_includes(&self, label: &str) -> bool {
        self.include
            .iter()
            .any(|pattern| pattern.selection_matches_ancestor(label))
    }

    pub(super) fn is_default_exclusion(&self, label: &str) -> bool {
        self.defaults
            && label
                .split('/')
                .any(|part| DEFAULT_EXCLUDES.contains(&part) || part.ends_with(".egg-info"))
    }

    pub(crate) fn exclusion(&self, label: &str) -> Option<&'static str> {
        self.exclusion_matching(label, |_| true)
    }

    pub(crate) fn explicit_file_exclusion(&self, label: &str) -> Option<&'static str> {
        self.exclusion_matching(label, |pattern| pattern.anchored)
    }

    fn exclusion_matching(
        &self,
        label: &str,
        applies: impl Fn(&Pattern) -> bool,
    ) -> Option<&'static str> {
        if self.explicitly_includes(label) {
            return None;
        }
        if self
            .exclude
            .iter()
            .any(|pattern| applies(pattern) && pattern.selection_matches_ancestor(label))
        {
            return Some("configured_exclusion");
        }
        if self.is_default_exclusion(label) {
            return Some("default_exclusion");
        }
        None
    }

    pub(crate) fn may_include_children(&self, label: &str) -> bool {
        // A relative pattern can match a path suffix that begins anywhere
        // below this directory, even when the directory itself is excluded.
        self.include.iter().any(|pattern| {
            !pattern.anchored
                || pattern.has_glob()
                || pattern.text.starts_with(&format!("{label}/"))
        })
    }

    pub(super) fn suppress_generated_findings(&self, label: &str, source: &str) -> bool {
        !self.include_generated
            && !self
                .keep_generated
                .iter()
                .chain(&self.include)
                .any(|pattern| pattern.selection_matches_ancestor(label))
            && source
                .lines()
                .take(80)
                .map(str::trim_start)
                .take_while(|line| line.is_empty() || line.starts_with('#'))
                .any(generated_marker)
    }
}

fn generated_marker(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    let words: Vec<_> = line
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '@'))
        .filter(|word| !word.is_empty())
        .collect();
    let do_not_edit = words
        .windows(3)
        .rposition(|words| words == ["do", "not", "edit"]);
    for start in 0..words.len() {
        let text = &words[start..];
        match text {
            ["@generated", ..] => return true,
            ["code", "generated", ..] | ["generated", "by", ..]
                if do_not_edit.is_some_and(|end| end >= start + 2) =>
            {
                return true;
            }
            ["this", "file" | "module" | "code", "is" | "was", rest @ ..]
            | ["this", "file" | "module" | "code", "has", "been", rest @ ..]
                if matches!(
                    rest,
                    ["generated" | "autogenerated", ..]
                        | ["auto" | "automatically", "generated", ..]
                ) =>
            {
                return true;
            }
            [
                "autogenerated",
                "by" | "from" | "file" | "code" | "using" | "with",
                ..,
            ]
            | [
                "auto" | "automatically",
                "generated",
                "by" | "from" | "file" | "code" | "using" | "with",
                ..,
            ] => {
                return true;
            }
            _ => {}
        }
    }
    false
}

#[derive(Default)]
struct PathRules {
    ignores: Vec<String>,
    whitelist: Vec<Pattern>,
    documented: Vec<(Pattern, String)>,
    temporary: Vec<(Pattern, String)>,
    lower: Vec<Pattern>,
    overrides: Vec<(Pattern, Vec<Pattern>)>,
}

impl Config {
    pub(super) fn ignores_rule(&self, rule_id: &str) -> bool {
        self.path_rules.ignores.iter().any(|rule| rule == rule_id)
    }

    pub(super) fn decision(&self, finding: &Finding) -> Decision {
        if self.ignores_rule(finding.rule_id) {
            return Decision::Suppress(format!("rule ignored ({})", finding.rule_id));
        }
        let name = finding.name.as_str();
        for (pattern, reason) in self
            .path_rules
            .temporary
            .iter()
            .chain(&self.path_rules.documented)
        {
            if pattern.matches(name) {
                return Decision::Whitelist(reason.clone());
            }
        }
        if let Some(pattern) = self
            .path_rules
            .whitelist
            .iter()
            .find(|pattern| pattern.matches(name))
        {
            return Decision::Whitelist(format!("matches '{}'", pattern.text));
        }
        for (path, patterns) in &self.path_rules.overrides {
            if path.path_matches(&finding.file)
                && patterns.iter().any(|pattern| pattern.matches(name))
            {
                return Decision::Whitelist(format!("per-file: {}", path.text));
            }
        }
        if self
            .path_rules
            .lower
            .iter()
            .any(|pattern| pattern.matches(name))
        {
            return Decision::Lower(30);
        }
        Decision::Keep
    }

    pub(super) fn unchanged(
        &self,
        path: &Path,
        options: &Options,
        policy: Option<&Policy>,
    ) -> bool {
        self.for_path(path, options, policy)
            .is_ok_and(|next| self.same_layers(&next))
    }

    pub(super) fn for_path(
        &self,
        path: &Path,
        options: &Options,
        policy: Option<&Policy>,
    ) -> Result<Self, ConfigError> {
        load_at(path, options, self.date, policy)
    }

    pub(super) fn same_layers(&self, other: &Self) -> bool {
        other.sources == self.sources && other.digests == self.digests
    }

    pub(super) fn input_digests(&self) -> impl Iterator<Item = (&String, &blake3::Hash)> {
        self.sources.iter().zip(&self.digests)
    }
}

pub(super) enum Decision {
    Keep,
    Suppress(String),
    Whitelist(String),
    Lower(u8),
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Layer {
    root: bool,
    exclude: Option<Vec<String>>,
    ignore: Option<Vec<String>>,
    whitelist: Option<Whitelist>,
    overrides: Option<BTreeMap<String, Override>>,
    include_generated: Option<bool>,
    quality_enabled: Option<bool>,
    gate: Option<GateLayer>,
    dead_code: Option<DeadCode>,
    nudges: Option<bool>,
    check_circular: Option<bool>,
    #[serde(skip)]
    warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Gate {
    pub(super) max_dead_code: Option<usize>,
    pub(super) max_quality: Option<usize>,
    pub(super) strict: bool,
    pub(super) require_complete: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GateLayer {
    max_dead_code: Option<usize>,
    max_quality: Option<usize>,
    strict: Option<bool>,
    coverage: GateCoverage,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GateCoverage {
    require_complete: Option<bool>,
}

/// Both scans read the same Git policy tree and normalize selection patterns
/// against the live project layout, including explicit absolute exclusions.
pub(super) struct Policy<'a> {
    pub(super) scan_root: &'a Path,
    pub(super) head_root: &'a Path,
    pub(super) base_root: &'a Path,
    pub(super) date: Date,
    pub(super) explicit: Option<&'a ExplicitPolicy>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Whitelist {
    Names(Vec<String>),
    Detailed(WhitelistTables),
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct WhitelistTables {
    names: Vec<String>,
    documented: BTreeMap<String, String>,
    temporary: BTreeMap<String, Temporary>,
    lower_confidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Temporary {
    reason: Option<String>,
    expires: Option<StringOrDate>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrDate {
    String(String),
    Date(toml::value::Datetime),
}

impl StringOrDate {
    fn text(self) -> String {
        match self {
            Self::String(value) => value,
            Self::Date(value) => value.to_string(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Override {
    whitelist: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub(super) enum FastapiRouterMode {
    #[default]
    Auto,
    Snapshot,
    Live,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct DeadCode {
    entrypoints: Option<Vec<Selector>>,
    fastapi_router_mode: Option<FastapiRouterMode>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Selector {
    name: Values,
    full_name: Values,
    module: Values,
    path: Values,
    #[serde(rename = "type")]
    kind: Values,
    #[serde(alias = "decorators")]
    decorator: Values,
    #[serde(alias = "base_classes")]
    base_class: Values,
    #[serde(alias = "parent_class")]
    parent: Option<ParentSelector>,
    reason: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ParentSelector {
    name: Values,
    full_name: Values,
    module: Values,
    path: Values,
    #[serde(alias = "base_classes")]
    base_class: Values,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum Values {
    #[default]
    Absent,
    One(String),
    Many(Vec<String>),
}

impl Values {
    fn compile(self) -> Result<Vec<Pattern>, ConfigError> {
        match self {
            Self::Absent => Ok(Vec::new()),
            Self::One(value) => Ok(vec![Pattern::new(&value)?]),
            Self::Many(values) if values.is_empty() => Err(ConfigError::new(
                "entrypoint selector values must not be empty",
            )),
            Self::Many(values) => patterns(&values),
        }
    }
}

#[derive(Clone)]
pub(super) struct Entrypoint {
    fields: Vec<(&'static str, Vec<Pattern>)>,
    locations: Option<Arc<BTreeSet<String>>>,
    pub(super) suppression: EntrypointSuppression,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) struct EntrypointSuppression {
    confidence: u8,
    reason: String,
    suppression_code: &'static str,
}

impl Entrypoint {
    fn new(selector: Selector) -> Result<Self, ConfigError> {
        let mut selectors = vec![
            ("name", selector.name),
            ("full_name", selector.full_name),
            ("module", selector.module),
            ("path", selector.path),
            ("type", selector.kind),
            ("decorator", selector.decorator),
            ("base_class", selector.base_class),
        ];
        if let Some(parent) = selector.parent {
            selectors.extend([
                ("parent_name", parent.name),
                ("parent_full_name", parent.full_name),
                ("parent_module", parent.module),
                ("parent_path", parent.path),
                ("parent_base_class", parent.base_class),
            ]);
        }
        let mut fields = Vec::new();
        for (kind, values) in selectors {
            let values = values.compile()?;
            if !values.is_empty() {
                fields.push((kind, values));
            }
        }
        if !fields
            .iter()
            .any(|(kind, _)| !matches!(*kind, "type" | "path" | "module"))
        {
            return Err(ConfigError::new(
                "entrypoint selector requires a symbol or identity",
            ));
        }
        Ok(Self {
            fields,
            locations: None,
            suppression: EntrypointSuppression {
                confidence: 0,
                reason: selector
                    .reason
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or_else(|| DEFAULT_ENTRYPOINT_REASON.into()),
                suppression_code: CONFIGURED_ENTRYPOINT,
            },
        })
    }

    pub(super) fn scoped(&self, locations: &Arc<BTreeSet<String>>) -> Self {
        let mut entrypoint = self.clone();
        entrypoint.locations = Some(Arc::clone(locations));
        entrypoint
    }

    pub(super) fn matches(
        &self,
        file: &str,
        module: &str,
        name: &str,
        full_name: &str,
        qualifiers: &[(String, String)],
        phase03: bool,
    ) -> bool {
        if self
            .locations
            .as_ref()
            .is_some_and(|files| !files.contains(file))
        {
            return false;
        }
        self.fields.iter().all(|(kind, patterns)| {
            let matches = |value: &str| patterns.iter().any(|pattern| pattern.matches(value));
            match *kind {
                "path" => patterns.iter().any(|pattern| pattern.path_matches(file)),
                "module" => matches(module),
                "name" => {
                    matches(name)
                        || qualifiers
                            .iter()
                            .any(|(key, value)| key == "method_display_name" && matches(value))
                }
                "full_name" => matches(full_name),
                other => qualifiers.iter().any(|(key, value)| {
                    key == other
                        && (matches(value)
                            || phase03
                                && matches!(
                                    other,
                                    "decorator" | "base_class" | "parent_base_class"
                                )
                                && value
                                    .rsplit_once('.')
                                    .is_some_and(|(_, name)| matches(name)))
                }),
            }
        })
    }
}

fn patterns(values: &[String]) -> Result<Vec<Pattern>, ConfigError> {
    values.iter().map(|value| Pattern::new(value)).collect()
}

fn selection_patterns(values: &[String], input: &Path) -> Result<Vec<Pattern>, ConfigError> {
    values
        .iter()
        .map(|value| Pattern::selection(value, input))
        .collect()
}

fn directory_selection_patterns(
    values: &[String],
    input: &Path,
) -> Result<Vec<Pattern>, ConfigError> {
    let mut patterns = selection_patterns(values, input)?;
    if patterns.is_empty() {
        return Ok(patterns);
    }
    let Ok(directory) = input.canonicalize() else {
        return Ok(patterns);
    };
    if !directory.is_dir() {
        return Ok(patterns);
    }
    // Pinned Skylos also matches a literal after stripping its longest
    // prefix that is a suffix of the scan directory's path components.
    let directory = directory.to_string_lossy().replace('\\', "/");
    let directory: Vec<_> = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let rebased = patterns
        .iter()
        .filter(|pattern| !pattern.anchored && !pattern.has_glob())
        .filter_map(|pattern| {
            let parts: Vec<_> = pattern
                .text
                .split('/')
                .filter(|part| !part.is_empty() && *part != ".")
                .collect();
            let prefix = (1..=directory.len().min(parts.len())).rev().find(|&len| {
                parts[..len]
                    .iter()
                    .zip(&directory[directory.len() - len..])
                    .all(|(part, dir)| {
                        part == dir || (cfg!(windows) && part.eq_ignore_ascii_case(dir))
                    })
            })?;
            (prefix < parts.len()).then(|| parts[prefix..].join("/"))
        })
        .map(Pattern::new_selection)
        .collect::<Result<Vec<_>, _>>()?;
    patterns.extend(rebased);
    Ok(patterns)
}

#[cfg(test)]
pub(super) fn load(path: &Path, options: &Options) -> Result<Config, ConfigError> {
    load_for_scan(path, options, None)
}

pub(super) fn load_for_scan(
    path: &Path,
    options: &Options,
    policy: Option<&Policy>,
) -> Result<Config, ConfigError> {
    let date = policy.map_or_else(|| OffsetDateTime::now_utc().date(), |policy| policy.date);
    load_at(path, options, date, policy)
}

fn load_at(
    path: &Path,
    options: &Options,
    date: Date,
    policy: Option<&Policy>,
) -> Result<Config, ConfigError> {
    let confidence = options.confidence.unwrap_or(60);
    if confidence > 100 {
        return Err(ConfigError::new("confidence must be between 0 and 100"));
    }
    if !(1..=32).contains(&options.workers) {
        return Err(ConfigError::new("workers must be between 1 and 32"));
    }
    let mut sources = Vec::new();
    let mut digests = Vec::new();
    let mut excludes = Vec::new();
    let mut include_generated = false;
    let mut quality_enabled = false;
    let mut gate = Gate {
        max_quality: Some(10),
        ..Gate::default()
    };
    let mut selectors = Vec::new();
    let mut fastapi_router_mode = FastapiRouterMode::Auto;
    let mut whitelist = WhitelistTables::default();
    let mut path_rules = PathRules::default();
    let mut warnings = Vec::new();

    for (file, layer, digest) in layers(path, options, policy)? {
        sources.push(file.to_string_lossy().replace('\\', "/"));
        digests.push(digest);
        warnings.extend(layer.warnings);
        if let Some(values) = layer.exclude {
            excludes = values;
        }
        if let Some(values) = layer.ignore {
            path_rules.ignores = values;
        }
        if let Some(values) = layer.whitelist {
            whitelist = match values {
                Whitelist::Names(names) => WhitelistTables {
                    names,
                    ..WhitelistTables::default()
                },
                Whitelist::Detailed(tables) => tables,
            };
        }
        if let Some(values) = layer.overrides {
            path_rules.overrides = values
                .into_iter()
                .map(|(path, entry)| Ok((Pattern::new(&path)?, patterns(&entry.whitelist)?)))
                .collect::<Result<_, ConfigError>>()?;
        }
        if let Some(value) = layer.include_generated {
            include_generated = value;
        }
        if let Some(value) = layer.quality_enabled {
            if options.profile != super::Profile::SkylosPhase03 {
                return Err(ConfigError::new(
                    "quality_enabled requires the skylos-0.3 profile",
                ));
            }
            quality_enabled = value;
        }
        if let Some(values) = layer.gate {
            if options.profile != super::Profile::SkylosPhase03 {
                return Err(ConfigError::new(
                    "gate configuration requires the skylos-0.3 profile",
                ));
            }
            gate.max_dead_code = values.max_dead_code.or(gate.max_dead_code);
            gate.max_quality = values.max_quality.or(gate.max_quality);
            gate.strict = values.strict.unwrap_or(gate.strict);
            gate.require_complete = values
                .coverage
                .require_complete
                .unwrap_or(gate.require_complete);
        }
        if let Some(dead_code) = layer.dead_code {
            if let Some(values) = dead_code.entrypoints {
                selectors = values
                    .into_iter()
                    .map(Entrypoint::new)
                    .collect::<Result<_, _>>()?;
            }
            if let Some(mode) = dead_code.fastapi_router_mode {
                if options.profile != super::Profile::SkylosPhase03 {
                    return Err(ConfigError::new(
                        "fastapi_router_mode requires the skylos-0.3 profile",
                    ));
                }
                fastapi_router_mode = mode;
            }
        }
    }
    excludes.extend(options.excludes.iter().cloned());
    path_rules.whitelist = patterns(&whitelist.names)?;
    path_rules.lower = patterns(&whitelist.lower_confidence)?;
    path_rules.documented = whitelist
        .documented
        .into_iter()
        .map(|(pattern, reason)| Ok((Pattern::new(&pattern)?, reason)))
        .collect::<Result<_, ConfigError>>()?;

    for (pattern, temporary) in whitelist.temporary {
        let reason = temporary
            .reason
            .unwrap_or_else(|| "temporary whitelist".into());
        let expires = temporary.expires.map(StringOrDate::text);
        if let Some(expires) = expires.as_deref() {
            match parse_date(expires) {
                Some(expiry) if expiry >= date => {}
                Some(_) => {
                    warnings.push(format!("whitelist for {pattern:?} expired on {expires}"));
                    continue;
                }
                None => {
                    warnings.push(format!(
                        "whitelist for {pattern:?} has an invalid expiry {expires:?}"
                    ));
                    continue;
                }
            }
        }
        path_rules.temporary.push((
            Pattern::new(&pattern)?,
            format!(
                "{reason} (expires: {})",
                expires.as_deref().unwrap_or("None")
            ),
        ));
    }
    let layout;
    let path = if let Some(policy) = policy {
        layout = policy.head_root.join(policy_relative(path, policy)?);
        layout.as_path()
    } else {
        path
    };
    Ok(Config {
        gate,
        entrypoints: selectors,
        fastapi_router_mode,
        confidence,
        quality_enabled,
        date,
        sources,
        digests,
        warnings,
        path_rules,
        selection: Selection {
            include: directory_selection_patterns(&options.includes, path)?,
            exclude: directory_selection_patterns(&excludes, path)?,
            keep_generated: selection_patterns(&options.generated_keep_paths, path)?,
            defaults: !options.no_default_excludes,
            include_generated: options.include_generated.unwrap_or(include_generated),
        },
    })
}

fn parse_date(value: &str) -> Option<Date> {
    let [year, month, day]: [_; 3] = value.split('-').collect::<Vec<_>>().try_into().ok()?;
    if (year.len(), month.len(), day.len()) != (4, 2, 2) {
        return None;
    }
    Date::from_calendar_date(
        year.parse().ok()?,
        Month::try_from(month.parse::<u8>().ok()?).ok()?,
        day.parse().ok()?,
    )
    .ok()
}

type ConfigLayer = (PathBuf, Layer, blake3::Hash);

pub(super) struct ExplicitPolicy {
    path: PathBuf,
    bytes: Vec<u8>,
}

pub(super) fn explicit_policy(options: &Options) -> Result<Option<ExplicitPolicy>, ConfigError> {
    explicit_path(options)
        .map(|path| {
            let bytes = read_layer_bytes(&path)?;
            Ok(ExplicitPolicy { path, bytes })
        })
        .transpose()
}

fn explicit_path(options: &Options) -> Option<PathBuf> {
    options
        .config_file
        .clone()
        .or_else(|| std::env::var_os("SKYLOS_CONFIG_FILE").map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
}

fn policy_relative<'a>(path: &'a Path, policy: &Policy) -> Result<&'a Path, ConfigError> {
    path.strip_prefix(policy.scan_root)
        .map_err(|_| ConfigError::new("analysis configuration path is outside the Git repository"))
}

fn layers(
    path: &Path,
    options: &Options,
    policy: Option<&Policy>,
) -> Result<Vec<ConfigLayer>, ConfigError> {
    for variable in ["SKYLOS_POLICY_BASE", "SKYLOS_SYNCED_POLICY_FILE"] {
        if (policy.is_none() || variable != "SKYLOS_POLICY_BASE")
            && std::env::var_os(variable).is_some_and(|value| !value.is_empty())
        {
            return Err(ConfigError::new(format!(
                "{variable} is outside the local dead-code profile"
            )));
        }
    }
    let explicit = match policy {
        Some(policy) => policy.explicit.map(|input| {
            parse_layer(&input.path, &input.bytes, false).map(|layer| (input.path.clone(), layer))
        }),
        None => {
            explicit_path(options).map(|path| read_layer(&path, false).map(|layer| (path, layer)))
        }
    };
    if let Some(explicit) = explicit {
        let (path, layer) = explicit?;
        return layer
            .map(|(data, digest)| vec![(path.clone(), data, digest)])
            .ok_or_else(|| ConfigError::new(format!("no Skylos config in {}", path.display())));
    }
    let cwd = std::env::current_dir().map_err(ConfigError::new)?;
    let absolute = cwd.join(path);
    // Source discovery diagnoses a symlink target using the requested path.
    let absolute = if absolute
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_symlink())
    {
        absolute
    } else {
        absolute.canonicalize().unwrap_or(absolute)
    };
    let start = if absolute.is_file()
        || (!absolute.exists() && absolute.extension() == Some(OsStr::new("py")))
    {
        absolute.parent().unwrap_or(&absolute)
    } else {
        absolute.as_path()
    };
    let mapped;
    let start = if let Some(policy) = policy {
        mapped = policy.base_root.join(policy_relative(start, policy)?);
        &mapped
    } else {
        start
    };
    let recover_project_fields =
        options.profile == super::Profile::SkylosPhase03 && policy.is_none();
    let mut result = Vec::new();
    for (depth, directory) in start.ancestors().enumerate() {
        if depth >= MAX_CONFIG_LAYERS {
            return Err(ConfigError::new("configuration ancestor limit exceeded"));
        }
        if directory.join(".skylos/config.yaml").exists() {
            return Err(ConfigError::new(format!(
                "synced Skylos configuration in {} is outside the local dead-code profile",
                directory.display()
            )));
        }
        let mut stop = policy.map_or_else(
            || directory.join(".git").exists(),
            |policy| directory == policy.base_root,
        );
        for filename in [".skylos.toml", "skylos.toml", "pyproject.toml"] {
            let file = directory.join(filename);
            if !file.try_exists().map_err(ConfigError::new)? {
                continue;
            }
            if let Some((layer, digest)) = read_layer(&file, recover_project_fields)? {
                stop |= layer.root;
                let file = policy.map_or(file.clone(), |policy| {
                    policy.head_root.join(
                        file.strip_prefix(policy.base_root)
                            .expect("base policy path"),
                    )
                });
                result.push((file, layer, digest));
                break;
            }
        }
        if stop {
            break;
        }
    }
    result.reverse();
    Ok(result)
}

fn read_layer(
    file: &Path,
    recover_project_fields: bool,
) -> Result<Option<(Layer, blake3::Hash)>, ConfigError> {
    parse_layer(file, &read_layer_bytes(file)?, recover_project_fields)
}

fn read_layer_bytes(file: &Path) -> Result<Vec<u8>, ConfigError> {
    use std::io::Read;
    let failure =
        |error: &dyn std::fmt::Display| ConfigError::new(format!("{}: {error}", file.display()));
    let input = fs::File::open(file).map_err(|error| failure(&error))?;
    if !input.metadata().map_err(|error| failure(&error))?.is_file() {
        return Err(ConfigError::new(format!(
            "{} is not a regular config file",
            file.display()
        )));
    }
    let mut bytes = Vec::new();
    input
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| failure(&error))?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ConfigError::new(format!(
            "{} exceeds the configuration size limit",
            file.display()
        )));
    }
    Ok(bytes)
}

fn parse_layer(
    file: &Path,
    bytes: &[u8],
    recover_project_fields: bool,
) -> Result<Option<(Layer, blake3::Hash)>, ConfigError> {
    let failure =
        |error: &dyn std::fmt::Display| ConfigError::new(format!("{}: {error}", file.display()));
    let text = std::str::from_utf8(bytes).map_err(|error| failure(&error))?;
    let mut table = toml::from_str::<toml::Value>(text).map_err(|error| failure(&error))?;
    let project = file.file_name() == Some(OsStr::new("pyproject.toml"));
    if let Some(value) = table.get("tool").and_then(|tool| tool.get("skylos")) {
        table = value.clone();
    } else if project {
        return Ok(None);
    }
    let mut warnings = Vec::new();
    // Discovered pyproject settings may come from the broader Skylos analyzer.
    // Dedicated files, explicit configuration and Git policy stay strict.
    if recover_project_fields
        && project
        && let Some(config) = table.as_table_mut()
    {
        for key in ["complexity", "max_args"] {
            if config.remove(key).is_some() {
                warnings.push(format!(
                    "{}: ignored tool.skylos.{key}, a quality threshold outside the dead-code profile",
                    file.display()
                ));
            }
        }
        if config.get("ignore").is_some_and(|value| !value.is_array()) {
            config.insert("ignore".into(), toml::Value::Array(Vec::new()));
            warnings.push(format!(
                "{}: ignored malformed tool.skylos.ignore, expected an array of rule IDs",
                file.display()
            ));
        }
    }
    let mut layer: Layer = table.try_into().map_err(|error| failure(&error))?;
    if layer.nudges == Some(true) || layer.check_circular == Some(true) {
        return Err(ConfigError::new(format!(
            "{} enables analysis outside the Skylos dead-code profile",
            file.display()
        )));
    }
    layer.warnings = warnings;
    Ok(Some((layer, blake3::hash(bytes))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phase02::{Category, Profile};

    #[test]
    fn discovered_phase03_project_recovers_legacy_config_fields_independently() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::write(
            root.join(".skylos.toml"),
            "root = true\nignore = ['SKY-U002']\n[gate]\nmax_dead_code = 0\n",
        )
        .unwrap();
        let package = root.join("package");
        fs::create_dir(&package).unwrap();
        let path = package.join("pyproject.toml");
        let legacy = "complexity = 'boom'\nmax_args = false\nexclude = ['vendor']\n";
        fs::write(&path, format!("[tool.skylos]\n{legacy}ignore = 1\n")).unwrap();
        let options = Options {
            profile: Profile::SkylosPhase03,
            ..Options::default()
        };

        let recovered = load(&package, &options).unwrap();
        assert!(!recovered.ignores_rule("SKY-U002"));
        assert!(!recovered.ignores_rule("SKY-U001"));
        assert_eq!(recovered.gate.max_dead_code, Some(0));
        assert_eq!(
            recovered.selection.exclusion("vendor"),
            Some("configured_exclusion")
        );
        assert_eq!(recovered.sources.len(), 2);
        assert_eq!(recovered.warnings.len(), 3);
        for key in ["complexity", "max_args", "ignore"] {
            assert!(recovered.warnings.iter().any(|message| {
                message.contains("pyproject.toml")
                    && message.contains(&format!("tool.skylos.{key}"))
            }));
        }
        assert!(recovered.unchanged(&package, &options, None));
        fs::write(&path, format!("[tool.skylos]\n{legacy}ignore = 2\n")).unwrap();
        assert!(!recovered.unchanged(&package, &options, None));

        fs::write(
            &path,
            format!("[tool.skylos]\n{legacy}ignore = ['SKY-U001']\n"),
        )
        .unwrap();
        let explicit_ignore = load(&package, &options).unwrap();
        assert!(explicit_ignore.ignores_rule("SKY-U001"));
        assert!(!explicit_ignore.ignores_rule("SKY-U002"));
        assert_eq!(explicit_ignore.warnings.len(), 2);
    }

    #[test]
    fn phase03_project_recovery_does_not_drop_other_policy_errors() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let path = root.join("pyproject.toml");
        fs::write(&path, "[tool.skylos]\nroot = true\nignore = 1\n").unwrap();
        let phase03 = Options {
            profile: Profile::SkylosPhase03,
            ..Options::default()
        };
        assert!(load(root, &Options::default()).is_err());
        assert!(
            load(
                root,
                &Options {
                    config_file: Some(path.clone()),
                    ..phase03.clone()
                }
            )
            .is_err()
        );
        let resolved_root = root.canonicalize().unwrap();
        let policy = Policy {
            scan_root: &resolved_root,
            head_root: &resolved_root,
            base_root: &resolved_root,
            date: OffsetDateTime::now_utc().date(),
            explicit: None,
        };
        let error = load_for_scan(root, &phase03, Some(&policy))
            .err()
            .expect("malformed Git policy should fail");
        assert!(error.to_string().contains("ignore"), "{error}");

        for invalid in [
            "ignroe = ['SKY-U001']",
            "exclude = 1",
            "[tool.skylos.gate]\nstrict = 'true'",
            "[tool.skylos.dead_code]\nentrypoints = 'not a selector list'",
        ] {
            fs::write(
                &path,
                format!("[tool.skylos]\nroot = true\nignore = 1\ncomplexity = 'boom'\n{invalid}\n"),
            )
            .unwrap();
            assert!(load(root, &phase03).is_err(), "{invalid}");
        }
        fs::write(root.join(".skylos.toml"), "root = true\nignore = 1\n").unwrap();
        assert!(load(root, &phase03).is_err());
    }

    #[test]
    fn path_selection_honors_default_and_forced_includes() {
        let flags = Options {
            includes: vec!["vendor/keep.py".into()],
            excludes: vec!["nested/private*.py".into()],
            ..Options::default()
        };
        let root = tempfile::tempdir().unwrap();
        let config = load(root.path(), &flags).unwrap();
        assert_eq!(
            config.selection.exclusion("vendor"),
            Some("default_exclusion")
        );
        assert!(config.selection.may_include_children("vendor"));
        assert_eq!(config.selection.exclusion("vendor/keep.py"), None);
        assert_eq!(
            config.selection.exclusion("vendor/skip.py"),
            Some("default_exclusion")
        );
        assert_eq!(
            config.selection.exclusion("nested/private_01.py"),
            Some("configured_exclusion")
        );
        assert_eq!(config.selection.exclusion("nested/public.py"), None);
    }

    #[test]
    fn temporary_whitelists_expire_after_their_declared_date() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join(".skylos.toml");
        fs::write(
            &path,
            r#"
[whitelist.temporary.active]
reason = "external consumer"
expires = 2026-01-02
[whitelist.temporary.expired]
reason = "old consumer"
expires = "2026-01-01"
[whitelist.temporary.invalid]
expires = "not a date"
"#,
        )
        .unwrap();
        let config = load_at(
            project.path(),
            &Options {
                config_file: Some(path),
                ..Options::default()
            },
            Date::from_calendar_date(2026, Month::January, 2).unwrap(),
            None,
        )
        .unwrap();
        let finding = |name: &str| Finding {
            category: Category::Function,
            name: name.into(),
            full_name: format!("main.{name}"),
            identity_name: format!("main.{name}"),
            file: "main.py".into(),
            line: 1,
            column: 1,
            method_owner: None,
            function_local_class: false,
            function_local_binding: false,
            declaration_whitelist: None,
            confidence: 90,
            deprecated_api: false,
            signature_parameter: false,
            rule_id: "SKY-U001",
            reason: "no_call_path_from_root",
        };
        assert!(
            matches!(config.decision(&finding("active")), Decision::Whitelist(reason) if reason.contains("external consumer"))
        );
        assert!(matches!(
            config.decision(&finding("expired")),
            Decision::Keep
        ));
        assert!(matches!(
            config.decision(&finding("invalid")),
            Decision::Keep
        ));
        assert_eq!(config.warnings.len(), 2);
    }
}
