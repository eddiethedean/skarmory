use super::*;
use regex::Regex;

type LazyAttachMetadata = (String, Vec<String>, BTreeMap<String, String>);

#[derive(Default)]
struct DocumentationReferences {
    objects: BTreeSet<String>,
    instance_calls: BTreeSet<String>,
    object_suffixes: BTreeSet<String>,
    modules: BTreeMap<String, Vec<ModuleSelection>>,
    module_suffixes: BTreeMap<String, Vec<ModuleSelection>>,
}

#[derive(Clone, Default)]
struct ModuleSelection {
    members: Option<BTreeSet<String>>,
    excluded: BTreeSet<String>,
    show_undocumented: bool,
    explicit_all_members: bool,
    filters: Option<Vec<DocumentationFilter>>,
}

#[derive(Clone)]
struct DocumentationFilter {
    include: bool,
    pattern: Regex,
}

#[cfg(test)]
fn documentation_references(source: &str) -> DocumentationReferences {
    documentation_references_for(source, false)
}

fn documentation_references_for(source: &str, markdown: bool) -> DocumentationReferences {
    let lines: Vec<_> = source.lines().collect();
    let mut references = DocumentationReferences::default();
    let mut current_module = None::<String>;
    let mut fence = None::<(char, usize)>;
    let mut code_indent = None::<usize>;
    let mut comment_indent = None::<usize>;
    let mut html_comment = false;
    let mut html_comment_block = false;
    let mut html_literal = None::<&'static str>;
    let mut index = 0;
    while index < lines.len() {
        if markdown && let Some((character, width)) = fence {
            if markdown_fence_close(lines[index], character, width) {
                fence = None;
            }
            index += 1;
            continue;
        }
        let markdown_line = markdown.then(|| markdown_quote_content(lines[index]));
        if markdown_line
            .as_deref()
            .is_some_and(|line| !line.trim().is_empty() && indentation(line) >= 4)
        {
            index += 1;
            continue;
        }
        let markdown_comment_line = markdown
            && (html_comment_block
                || (!html_comment
                    && markdown_line
                        .as_deref()
                        .is_some_and(|line| line.trim_start().starts_with("<!--"))));
        if markdown_comment_line {
            html_comment_block = true;
        }
        let mut visible = strip_html_comments(lines[index], &mut html_comment);
        if markdown_comment_line {
            if !html_comment {
                html_comment_block = false;
            }
            index += 1;
            continue;
        }
        visible = strip_html_literal_sections(&visible, &mut html_literal);
        let quoted;
        let line = if markdown {
            quoted = markdown_quote_content(&visible);
            quoted.as_str()
        } else {
            visible.as_str()
        };
        let trimmed = line.trim();
        if markdown && !trimmed.is_empty() && indentation(line) >= 4 {
            index += 1;
            continue;
        }
        if let Some(indent) = comment_indent {
            if trimmed.is_empty() || indentation(line) > indent {
                index += 1;
                continue;
            }
            comment_indent = None;
        }
        if markdown && let Some((character, width, name, argument)) = myst_directive(trimmed) {
            let mut end = index + 1;
            let mut closed = false;
            while end < lines.len() {
                let candidate = markdown_quote_content(lines[end]);
                let candidate = candidate.trim();
                if candidate.starts_with(character)
                    && candidate.chars().all(|value| value == character)
                    && candidate.chars().count() >= width
                {
                    closed = true;
                    break;
                }
                end += 1;
            }
            if closed {
                let block = &lines[index + 1..end];
                if object_directive(&name) {
                    if !block_has_private_marker(block)
                        && let Some(target) = normalize_target(argument, current_module.as_deref())
                    {
                        insert_object(&mut references, target);
                    }
                } else if name == "automodule"
                    && let Some(module) = normalize_target(argument, current_module.as_deref())
                    && let Some((members, excluded, show_undocumented)) =
                        module_members(&lines[..end], index, indentation(line))
                {
                    if members.is_empty() {
                        insert_module(
                            &mut references,
                            module,
                            ModuleSelection {
                                excluded,
                                show_undocumented,
                                ..ModuleSelection::default()
                            },
                        );
                    } else if members.len() == 1 && members[0] == "*" {
                        insert_module(
                            &mut references,
                            module,
                            ModuleSelection {
                                excluded,
                                show_undocumented: true,
                                ..ModuleSelection::default()
                            },
                        );
                    } else {
                        for member in members {
                            if !excluded.contains(&member)
                                && let Some(target) =
                                    normalize_target(&format!("{module}.{member}"), None)
                            {
                                insert_object(&mut references, target);
                            }
                        }
                    }
                } else if name == "autosummary" {
                    for target in indented_entries(&lines, index, indentation(line)) {
                        if let Some(target) = normalize_target(target, current_module.as_deref()) {
                            insert_object(&mut references, target);
                        }
                    }
                } else if name == "eval-rst" {
                    let nested = documentation_references_for(&block.join("\n"), false);
                    merge_documentation_references(&mut references, nested);
                }
                index = end + 1;
            } else {
                // An unclosed directive fence is still a code fence.
                index = lines.len();
            }
            continue;
        }
        if markdown && let Some(opening) = markdown_fence_open(line) {
            fence = Some(opening);
            index += 1;
            continue;
        }
        if let Some(indent) = code_indent {
            if trimmed.is_empty() || indentation(line) > indent {
                index += 1;
                continue;
            }
            code_indent = None;
        }
        if !markdown && is_code_directive(trimmed) {
            code_indent = Some(indentation(line));
            index += 1;
            continue;
        }
        if !markdown
            && (trimmed == ".." || (trimmed.starts_with(".. ") && any_directive(trimmed).is_none()))
        {
            comment_indent = Some(indentation(line));
            index += 1;
            continue;
        }
        if !markdown
            && let Some(value) = directive_argument(trimmed, "currentmodule")
                .or_else(|| directive_argument(trimmed, "module"))
        {
            current_module = normalize_target(value, None);
            index += 1;
            continue;
        }
        if !markdown && let Some((name, argument)) = any_directive(trimmed) {
            if name == "automodule" {
                let Some(module) = normalize_target(argument, current_module.as_deref()) else {
                    index += 1;
                    continue;
                };
                if let Some((members, excluded, show_undocumented)) =
                    module_members(&lines, index, indentation(line))
                {
                    if members.is_empty() {
                        insert_module(
                            &mut references,
                            module,
                            ModuleSelection {
                                excluded,
                                show_undocumented,
                                ..ModuleSelection::default()
                            },
                        );
                    } else if members.len() == 1 && members[0] == "*" {
                        insert_module(
                            &mut references,
                            module,
                            ModuleSelection {
                                excluded,
                                show_undocumented: true,
                                ..ModuleSelection::default()
                            },
                        );
                    } else {
                        for member in members {
                            if !excluded.contains(&member) {
                                insert_object(&mut references, format!("{module}.{member}"));
                            }
                        }
                    }
                }
                index += 1;
                continue;
            }
            if name == "autosummary" {
                for target in indented_entries(&lines, index, indentation(line)) {
                    if let Some(target) = normalize_target(target, current_module.as_deref()) {
                        insert_object(&mut references, target);
                    }
                }
                index += 1;
                continue;
            }
            if name == "currentmodule" || name == "module" {
                index += 1;
                continue;
            }
            if object_directive(&name)
                && !directive_is_private(&lines, index, indentation(line))
                && let Some(target) = normalize_target(argument, current_module.as_deref())
            {
                insert_object(&mut references, target);
                index += 1;
                continue;
            }
            if !matches!(
                name.as_str(),
                "currentmodule" | "module" | "automodule" | "autosummary"
            ) && !object_directive(&name)
            {
                comment_indent = Some(indentation(line));
                index += 1;
                continue;
            }
        }
        if markdown
            && let Some(target) = trimmed.strip_prefix(":::")
            && let Some(target) = normalize_target(target, current_module.as_deref())
        {
            if let Some(selection) = mkdocs_module_selection(&lines, index, indentation(line)) {
                insert_module(&mut references, target, selection);
            }
            index += 1;
            continue;
        }
        for target in role_targets(line, markdown) {
            if let Some(target) = normalize_target(&target, current_module.as_deref()) {
                insert_object(&mut references, target);
            }
        }
        if !markdown {
            let mut literals = line.split("``");
            literals.next();
            while let (Some(literal), Some(_)) = (literals.next(), literals.next()) {
                let literal = literal.trim();
                if let Some(open) = literal.find('(')
                    && closing_parenthesis_end(literal, open) == Some(literal.len())
                    && let Some(target) = normalize_target(&literal[..open], None)
                    && !target.starts_with('.')
                    && target.contains('.')
                {
                    references.instance_calls.insert(target);
                }
            }
        }
        if !markdown && any_directive(trimmed).is_none() && trimmed.ends_with("::") {
            code_indent = Some(indentation(line));
        }
        index += 1;
    }
    references
}

fn merge_documentation_references(
    target: &mut DocumentationReferences,
    source: DocumentationReferences,
) {
    target.objects.extend(source.objects);
    target.instance_calls.extend(source.instance_calls);
    target.object_suffixes.extend(source.object_suffixes);
    for (module, selections) in source.modules {
        target.modules.entry(module).or_default().extend(selections);
    }
    for (module, selections) in source.module_suffixes {
        target
            .module_suffixes
            .entry(module)
            .or_default()
            .extend(selections);
    }
}

fn strip_html_comments(line: &str, inside_comment: &mut bool) -> String {
    let mut visible = String::new();
    let mut cursor = 0;
    while cursor < line.len() {
        if *inside_comment {
            let Some(end) = line[cursor..].find("-->") else {
                return visible;
            };
            cursor += end + 3;
            *inside_comment = false;
        } else if let Some(start) = line[cursor..].find("<!--") {
            visible.push_str(&line[cursor..cursor + start]);
            cursor += start + 4;
            *inside_comment = true;
        } else {
            visible.push_str(&line[cursor..]);
            break;
        }
    }
    visible
}

fn strip_html_literal_sections(line: &str, inside: &mut Option<&'static str>) -> String {
    let lower = line.to_ascii_lowercase();
    let mut visible = String::new();
    let mut cursor = 0;
    while cursor < line.len() {
        if let Some(tag) = *inside {
            let closing = format!("</{tag}");
            let Some(start) = lower[cursor..].find(&closing) else {
                return visible;
            };
            let tag_start = cursor + start;
            let Some(end) = lower[tag_start..].find('>') else {
                return visible;
            };
            cursor = tag_start + end + 1;
            *inside = None;
            continue;
        }
        let next = ["pre", "script", "style", "textarea"]
            .into_iter()
            .filter_map(|tag| {
                let needle = format!("<{tag}");
                lower[cursor..]
                    .match_indices(&needle)
                    .find(|(offset, _)| {
                        let after = cursor + *offset + needle.len();
                        lower
                            .as_bytes()
                            .get(after)
                            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>')
                    })
                    .map(|(offset, _)| (cursor + offset, tag))
            })
            .min_by_key(|(offset, _)| *offset);
        let Some((tag_start, tag)) = next else {
            visible.push_str(&line[cursor..]);
            break;
        };
        visible.push_str(&line[cursor..tag_start]);
        let Some(end) = lower[tag_start..].find('>') else {
            *inside = Some(tag);
            break;
        };
        cursor = tag_start + end + 1;
        *inside = Some(tag);
    }
    visible
}

fn markdown_quote_content(line: &str) -> String {
    let mut content = line;
    loop {
        let trimmed = content.trim_start_matches([' ', '\t']);
        if content.len() - trimmed.len() > 3 {
            break;
        }
        let Some(quoted) = trimmed.strip_prefix('>') else {
            break;
        };
        content = quoted.trim_start_matches([' ', '\t']);
    }
    content.to_owned()
}

fn markdown_fence_open(line: &str) -> Option<(char, usize)> {
    let line = markdown_quote_content(line);
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let character = trimmed.chars().next()?;
    if !matches!(character, '`' | '~') {
        return None;
    }
    let width = trimmed
        .chars()
        .take_while(|value| *value == character)
        .count();
    (width >= 3).then_some((character, width))
}

fn markdown_fence_close(line: &str, character: char, width: usize) -> bool {
    let line = markdown_quote_content(line);
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let closing = trimmed
        .chars()
        .take_while(|value| *value == character)
        .count();
    closing >= width
        && trimmed[character.len_utf8() * closing..]
            .chars()
            .all(char::is_whitespace)
}

fn myst_directive(line: &str) -> Option<(char, usize, String, &str)> {
    let mut chars = line.chars();
    let character = chars.next()?;
    if !matches!(character, '`' | '~' | ':') {
        return None;
    }
    let width = line.chars().take_while(|value| *value == character).count();
    if width < 3 {
        return None;
    }
    let rest = line
        .get(character.len_utf8() * width..)?
        .strip_prefix('{')?;
    let (name, argument) = rest.split_once('}')?;
    let name = name.trim().strip_prefix("py:").unwrap_or(name.trim());
    (!name.is_empty()).then_some((character, width, name.to_owned(), argument.trim()))
}

fn insert_object(references: &mut DocumentationReferences, target: String) {
    if target.starts_with('.') {
        references
            .object_suffixes
            .insert(target.trim_start_matches('.').to_owned());
    } else {
        references.objects.insert(target);
    }
}

fn insert_module(
    references: &mut DocumentationReferences,
    target: String,
    selection: ModuleSelection,
) {
    if target.starts_with('.') {
        references
            .module_suffixes
            .entry(target.trim_start_matches('.').to_owned())
            .or_default()
            .push(selection);
    } else {
        references
            .modules
            .entry(target)
            .or_default()
            .push(selection);
    }
}

fn mkdocs_module_selection(lines: &[&str], index: usize, indent: usize) -> Option<ModuleSelection> {
    let mut end = index + 1;
    while end < lines.len() {
        if !lines[end].trim().is_empty() && indentation(lines[end]) <= indent {
            break;
        }
        end += 1;
    }
    let mut first = index + 1;
    while first < end && lines[first].trim().is_empty() {
        first += 1;
    }
    if first == end {
        return Some(ModuleSelection::default());
    }

    let first_value = lines[first].trim();
    if let Some(value) = first_value.strip_prefix("options:") {
        let value = value.trim();
        if value == "{}" {
            return Some(ModuleSelection::default());
        }
        if !value.is_empty() {
            return None;
        }
        let options_indent = indentation(lines[first]);
        let mut fields = first + 1;
        while fields < end && lines[fields].trim().is_empty() {
            fields += 1;
        }
        if fields == end {
            return Some(ModuleSelection::default());
        }
        if indentation(lines[fields]) <= options_indent {
            return None;
        }
        parse_mkdocs_options(lines, fields, end, indentation(lines[fields]))
    } else {
        parse_mkdocs_options(lines, first, end, indentation(lines[first]))
    }
}

fn parse_mkdocs_options(
    lines: &[&str],
    mut index: usize,
    end: usize,
    indent: usize,
) -> Option<ModuleSelection> {
    let mut selection = ModuleSelection::default();
    let mut seen = BTreeSet::new();
    while index < end {
        if lines[index].trim().is_empty() {
            index += 1;
            continue;
        }
        let current_indent = indentation(lines[index]);
        if current_indent < indent {
            break;
        }
        if current_indent != indent {
            return None;
        }
        let (key, value) = lines[index].trim().split_once(':')?;
        let key = key.trim();
        if key.is_empty() || !seen.insert(key.to_owned()) {
            return None;
        }
        let value = value.trim();
        index += 1;
        let values = if value.is_empty() {
            let mut items = Vec::new();
            while index < end {
                if lines[index].trim().is_empty() {
                    index += 1;
                    continue;
                }
                let item_indent = indentation(lines[index]);
                if item_indent <= indent {
                    break;
                }
                let item = lines[index].trim().strip_prefix("-")?.trim();
                if item.is_empty() {
                    return None;
                }
                items.push(parse_yaml_string(item)?);
                index += 1;
            }
            items
        } else {
            parse_inline_yaml_list(value)?
        };
        match key {
            "members" => {
                if value == "true" {
                    selection.show_undocumented = true;
                    selection.explicit_all_members = true;
                } else if value == "false" {
                    selection.members = Some(BTreeSet::new());
                } else if value.is_empty() || value.starts_with('[') {
                    selection.members = Some(values.into_iter().collect());
                } else {
                    return None;
                }
            }
            "show_if_no_docstring" => {
                if value == "true" || value == "yes" {
                    selection.show_undocumented = true;
                } else if value != "false" && value != "no" {
                    return None;
                }
            }
            "filters" => {
                if !value.is_empty() && !value.starts_with('[') {
                    return None;
                }
                let mut filters = Vec::with_capacity(values.len());
                for value in values {
                    let (include, pattern) = value
                        .strip_prefix('!')
                        .map_or((true, value.as_str()), |pattern| (false, pattern));
                    filters.push(DocumentationFilter {
                        include,
                        pattern: Regex::new(pattern).ok()?,
                    });
                }
                selection.filters = Some(filters);
            }
            "exclude" | "exclude-members" => {
                if !value.is_empty() && !value.starts_with('[') {
                    return None;
                }
                selection.excluded.extend(values);
            }
            _ => return None,
        }
    }
    Some(selection)
}

fn parse_inline_yaml_list(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    if value == "true" || value == "false" || value == "yes" || value == "no" {
        return Some(Vec::new());
    }
    if !value.starts_with('[') || !value.ends_with(']') {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut values = Vec::new();
    let mut start = 0;
    let mut quote = None;
    let mut escaped = false;
    for (offset, character) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' && quote == Some('"') {
            escaped = true;
            continue;
        }
        if let Some(open) = quote {
            if character == open {
                quote = None;
            }
        } else if matches!(character, '\'' | '"') {
            quote = Some(character);
        } else if character == ',' {
            values.push(parse_yaml_string(inner[start..offset].trim())?);
            start = offset + character.len_utf8();
        }
    }
    if quote.is_some() || escaped {
        return None;
    }
    values.push(parse_yaml_string(inner[start..].trim())?);
    Some(values)
}

fn parse_yaml_string(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() >= 2 {
        let first = value.as_bytes()[0] as char;
        let last = value.as_bytes()[value.len() - 1] as char;
        if matches!(first, '\'' | '"') && last == first {
            let inner = &value[1..value.len() - 1];
            if first == '"' && inner.contains('\\') {
                return None;
            }
            return Some(if first == '\'' {
                inner.replace("''", "'")
            } else {
                inner.to_owned()
            });
        }
    }
    if value.is_empty()
        || value.chars().any(char::is_whitespace)
        || value
            .chars()
            .any(|character| matches!(character, '[' | ']' | '{' | '}' | '&' | '*' | '!'))
    {
        return None;
    }
    Some(value.to_owned())
}

fn indentation(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count()
}

fn is_code_directive(line: &str) -> bool {
    let Some((name, _)) = any_directive(line) else {
        return false;
    };
    matches!(
        name.as_str(),
        "code" | "code-block" | "sourcecode" | "literalinclude"
    )
}

fn directive_argument<'a>(line: &'a str, wanted: &str) -> Option<&'a str> {
    let (name, argument) = any_directive(line)?;
    (name == wanted).then_some(argument)
}

fn any_directive(line: &str) -> Option<(String, &str)> {
    let line = line.strip_prefix(".. ")?;
    let (name, argument) = line.split_once("::")?;
    let name = name.trim().strip_prefix("py:").unwrap_or(name.trim());
    (!name.is_empty()).then_some((name.to_owned(), argument.trim()))
}

fn object_directive(name: &str) -> bool {
    matches!(
        name,
        "autoclass"
            | "autoattribute"
            | "attribute"
            | "autodata"
            | "autodecorator"
            | "autoexception"
            | "autofunction"
            | "automethod"
            | "autoproperty"
            | "class"
            | "decorator"
            | "exception"
            | "function"
            | "method"
            | "property"
            | "data"
    )
}

fn block_has_private_marker(lines: &[&str]) -> bool {
    lines
        .iter()
        .any(|line| matches!(line.trim(), ":meta private:" | "@private"))
}

fn directive_is_private(lines: &[&str], index: usize, indent: usize) -> bool {
    for line in lines.iter().skip(index + 1) {
        if line.trim().is_empty() {
            continue;
        }
        if indentation(line) <= indent {
            break;
        }
        if line.trim() == ":meta private:" || line.trim() == "@private" {
            return true;
        }
    }
    false
}

fn module_members(
    lines: &[&str],
    index: usize,
    indent: usize,
) -> Option<(Vec<String>, BTreeSet<String>, bool)> {
    let mut members = None;
    let mut excluded = BTreeSet::new();
    let mut show_undocumented = false;
    let mut options = BTreeSet::new();
    // The options form a single prefix of the directive block. A later field
    // list in the rendered body must not change member selection.
    for line in lines
        .iter()
        .skip(index + 1)
        .skip_while(|line| line.trim().is_empty())
    {
        if indentation(line) <= indent {
            break;
        }
        let Some((name, value)) = line
            .trim()
            .strip_prefix(':')
            .and_then(|line| line.split_once(':'))
        else {
            break;
        };
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        {
            break;
        }
        if !options.insert(name) {
            return None;
        }
        match name {
            "members" => members = Some(comma_names(value)),
            "exclude-members" => excluded.extend(comma_names(value)),
            "undoc-members" => show_undocumented = true,
            _ => {}
        }
    }
    members.map(|members| (members, excluded, show_undocumented))
}

fn indented_entries<'a>(lines: &[&'a str], index: usize, indent: usize) -> Vec<&'a str> {
    let mut targets = Vec::new();
    let mut in_entries = false;
    for line in lines.iter().skip(index + 1) {
        if line.trim().is_empty() {
            if in_entries {
                break;
            }
            continue;
        }
        if indentation(line) <= indent {
            break;
        }
        let target = line.trim();
        if target.starts_with(':') {
            continue;
        }
        in_entries = true;
        targets.push(target);
    }
    targets
}

fn comma_names(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn role_targets(line: &str, markdown: bool) -> Vec<String> {
    let mut targets = Vec::new();
    let mut index = 0;
    while index < line.len() {
        if line[index..].starts_with("](") {
            index = closing_parenthesis_end(line, index + 1).unwrap_or(line.len());
            continue;
        }
        let Some(character) = line.get(index..).and_then(|rest| rest.chars().next()) else {
            break;
        };
        if is_escaped(line, index) {
            index += character.len_utf8();
            continue;
        }
        if character == '`' {
            let width = line[index..]
                .chars()
                .take_while(|value| *value == '`')
                .count();
            let marker = "`".repeat(width);
            let Some(end) = line[index + marker.len()..].find(&marker) else {
                break;
            };
            let content_start = index + marker.len();
            let content_end = content_start + end;
            let suffix = content_end + marker.len();
            if !markdown
                && width == 1
                && let Some((role_end, role)) = trailing_role(line, suffix)
                && supported_role(role)
            {
                let mut target = line[content_start..content_end].trim();
                if let Some((_, value)) = target.rsplit_once('<')
                    && let Some(value) = value.strip_suffix('>')
                {
                    target = value.trim();
                }
                targets.push(target.to_owned());
                index = role_end;
            } else {
                index = suffix;
            }
            continue;
        }
        if character == ':' && markdown {
            index += character.len_utf8();
            continue;
        }
        if character != ':' && character != '{' {
            index += character.len_utf8();
            continue;
        }
        let close = if character == ':' { ':' } else { '}' };
        let after_start = index + character.len_utf8();
        let Some(kind_end) = line.get(after_start..).and_then(|rest| rest.find(close)) else {
            index += character.len_utf8();
            continue;
        };
        let kind = &line[after_start..after_start + kind_end];
        if !supported_role(kind) {
            index += character.len_utf8();
            continue;
        }
        let target_start = after_start + kind_end + close.len_utf8();
        if !line
            .get(target_start..)
            .is_some_and(|rest| rest.starts_with('`'))
        {
            index = target_start;
            continue;
        }
        let target_content = target_start + 1;
        let Some(end) = line.get(target_content..).and_then(|rest| rest.find('`')) else {
            break;
        };
        let mut target = line[target_content..target_content + end].trim();
        if let Some((_, value)) = target.rsplit_once('<')
            && let Some(value) = value.strip_suffix('>')
        {
            target = value.trim();
        }
        targets.push(target.to_owned());
        index = target_content + end + 1;
    }
    targets
}

fn supported_role(role: &str) -> bool {
    matches!(
        role.strip_prefix("py:").unwrap_or(role),
        "func"
            | "function"
            | "class"
            | "data"
            | "const"
            | "obj"
            | "exc"
            | "attr"
            | "meth"
            | "property"
    )
}

fn trailing_role(line: &str, index: usize) -> Option<(usize, &str)> {
    let suffix = line.get(index..)?.strip_prefix(':')?;
    let end = suffix.find(':')?;
    Some((index + end + 2, &suffix[..end]))
}

fn is_escaped(line: &str, index: usize) -> bool {
    line[..index]
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count()
        % 2
        == 1
}

fn closing_parenthesis_end(line: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut quote = None;
    let mut escaped = false;
    for (offset, character) in line[open..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' {
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            }
            continue;
        }
        if matches!(character, '\'' | '"') {
            quote = Some(character);
        } else if character == '(' {
            depth += 1;
        } else if character == ')' {
            depth -= 1;
            if depth == 0 {
                return Some(open + offset + character.len_utf8());
            }
        }
    }
    None
}

fn normalize_target(value: &str, context: Option<&str>) -> Option<String> {
    let mut target = value.trim();
    if let Some((_, value)) = target.rsplit_once('<')
        && let Some(value) = value.strip_suffix('>')
    {
        target = value.trim();
    }
    target = target.trim_matches('`').trim();
    target = target.strip_prefix('~').unwrap_or(target);
    target = target.strip_prefix('!').unwrap_or(target);
    let leading_dot = target.starts_with('.');
    let target_body = target.trim_start_matches('.');
    if target_body.is_empty()
        || !target_body
            .split('.')
            .all(|part| !part.is_empty() && skarmory_python::simple_name(part))
    {
        return None;
    }
    if leading_dot {
        return Some(format!(".{target_body}"));
    }
    if !target.contains('.')
        && let Some(context) = context
    {
        return Some(format!("{context}.{target}"));
    }
    Some(target.to_owned())
}

impl<'a> Graph<'a> {
    pub(super) fn proven_lazy_attach_unpack(
        &self,
        scope: ScopeId,
        statement: &Statement,
    ) -> Option<SymbolId> {
        if scope != self.scopes[scope].file {
            return None;
        }
        let StatementKind::AssignUnpack { names, value } = &statement.kind else {
            return None;
        };
        if names.len() != 3
            || names[0].text != "__getattr__"
            || names[1].text == "__getattr__"
            || names[2].text == "__getattr__"
            || self.scopes[scope]
                .names
                .get("__getattr__")
                .is_none_or(|bindings| bindings.len() != 1)
        {
            return None;
        }
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return None;
        };
        let attach = self.public_lazy_attach_provider(scope, statement.at, value, "attach")
            && self
                .lazy_attach_metadata(scope, statement.at, arguments, keywords)
                .is_some_and(|(package, _, _)| package == self.files[scope].module);
        let attach_stub =
            self.public_lazy_attach_provider(scope, statement.at, value, "attach_stub")
                && arguments.len() == 2
                && keywords.is_empty()
                && matches!(&arguments[0].kind, ExpressionKind::Name(name)
                if name == "__name__" && self.local(scope, "__name__", statement.at).is_none())
                && matches!(&arguments[1].kind, ExpressionKind::Name(name)
                if name == "__file__" && self.local(scope, "__file__", statement.at).is_none());
        if !(attach || attach_stub)
            || self.scopes[scope].body.iter().any(|later| {
                let mut generated = BTreeSet::from(["__getattr__"]);
                if names[2].text == "__all__" {
                    generated.insert("__all__");
                }
                position(later.at) > position(statement.at)
                    && statement_evaluates_export_name(later, &generated)
            })
        {
            return None;
        }
        let name = match &function.kind {
            ExpressionKind::Name(name) => name,
            ExpressionKind::Member(receiver, _) => {
                let ExpressionKind::Name(name) = &receiver.kind else {
                    return None;
                };
                name
            }
            _ => return None,
        };
        let LexicalBinding::Found(binding) = self.lexical_binding(scope, name, statement.at, true)
        else {
            return None;
        };
        Some(binding)
    }

    pub(super) fn lazy_public_api_exports(&mut self, file: ScopeId) -> (Vec<Export>, bool) {
        if !self.phase03 || !self.public_api_module_allowed(file) {
            return (Vec::new(), false);
        }
        let (mut exports, attached_all) = self.lazy_attach_exports(file);
        if attached_all {
            return (exports, true);
        }
        if self.has_runtime_all_boundary(file) {
            let Some(allowed) = self.runtime_all_names(file) else {
                return (exports, false);
            };
            let Some(hook) = self.local(file, "__getattr__", END) else {
                return (exports, false);
            };
            let Some(bindings) = self.scopes[file].names.get("__getattr__") else {
                return (exports, false);
            };
            if bindings.len() != 1 || bindings.first().copied() != Some(hook) {
                return (exports, false);
            }
            let mut branches = Vec::new();
            self.lazy_dispatch(hook, END, |name, branch| {
                if let LazyMember::Branch(branch) = branch {
                    branches.push((name.to_owned(), branch));
                }
                None
            });
            self.retain_lazy_branches(file, branches, Some(&allowed), &mut exports);
            return (exports, false);
        }

        let Some(hook) = self.local(file, "__getattr__", END) else {
            return (exports, false);
        };
        let Some(bindings) = self.scopes[file].names.get("__getattr__") else {
            return (exports, false);
        };
        if bindings.len() != 1 || bindings.first().copied() != Some(hook) {
            return (exports, false);
        }
        let mut branches = Vec::new();
        self.lazy_dispatch(hook, END, |name, branch| {
            if let LazyMember::Branch(branch) = branch {
                branches.push((name.to_owned(), branch));
            }
            None
        });
        self.retain_lazy_branches(file, branches, None, &mut exports);
        (exports, false)
    }

    fn retain_lazy_branches(
        &mut self,
        file: ScopeId,
        branches: Vec<(String, LazyBranch<'a>)>,
        allowed: Option<&BTreeSet<String>>,
        exports: &mut Vec<Export>,
    ) {
        const MAX_PUBLIC_LAZY_BRANCHES: usize = 512;
        if branches.len() > MAX_PUBLIC_LAZY_BRANCHES {
            self.scope_issue(
                file,
                Location { line: 1, column: 1 },
                "analysis_limit",
                "lazy public API exceeded 512 bounded export branches",
            );
            return;
        }
        let mut seen = BTreeSet::new();
        for (name, branch) in branches {
            if !seen.insert(name.clone())
                || !stub_name_is_public(&name)
                || allowed.is_some_and(|allowed| !allowed.contains(&name))
                || self.local(file, &name, END).is_some()
            {
                continue;
            }
            let first_issue = self.scope_issues.len();
            let value = self.lazy_value(file, &branch, 0, None);
            if value.contains_unknown() {
                // Without an explicit export list, an unresolved hook branch
                // does not establish a source target. Keep the candidate
                // findings and reserve incomplete coverage for a declared
                // name whose value cannot be resolved.
                if !self.has_runtime_all_boundary(file) {
                    self.scope_issues.truncate(first_issue);
                }
                continue;
            }
            if !self.lazy_value_is_public(&value)
                || !self.lazy_value_obeys_implementation_all(&value)
            {
                continue;
            }
            exports.push(Export {
                scope: file,
                at: branch.at,
                kind: "lazy_export",
                value,
            });
        }
    }

    fn lazy_attach_exports(&mut self, file: ScopeId) -> (Vec<Export>, bool) {
        let assignments: Vec<_> = self.scopes[file]
            .body
            .iter()
            .filter(|statement| {
                matches!(
                    &statement.kind,
                    StatementKind::AssignUnpack { names, .. }
                        if names.len() == 3
                            && names[0].text == "__getattr__"
                            && names[1].text != "__getattr__"
                            && names[2].text != "__getattr__"
                )
            })
            .collect();
        let [statement] = assignments.as_slice() else {
            return (Vec::new(), false);
        };
        let Some(_) = self.proven_lazy_attach_unpack(file, statement) else {
            return (Vec::new(), false);
        };
        let StatementKind::AssignUnpack { names, value } = &statement.kind else {
            unreachable!("assignment filter requires tuple unpacking")
        };
        let at = statement.at;
        let ExpressionKind::Call {
            arguments,
            keywords,
            ..
        } = &value.kind
        else {
            return (Vec::new(), false);
        };
        let generated_all = names[2].text == "__all__";
        let allowed = if !generated_all && self.has_runtime_all_boundary(file) {
            let Some(names) = self.runtime_all_names(file) else {
                return (Vec::new(), false);
            };
            Some(names)
        } else {
            None
        };
        let attach = self.public_lazy_attach_provider(file, at, value, "attach");
        let attach_stub = self.public_lazy_attach_provider(file, at, value, "attach_stub");
        if !attach {
            if !attach_stub {
                return (Vec::new(), false);
            }
            let Some(exports) = self.attach_stub_exports(file, at, arguments, keywords) else {
                self.scope_issue(
                    file,
                    at,
                    "opaque_exports",
                    "lazy attachment exports could not be resolved from the selected stub",
                );
                return (Vec::new(), generated_all);
            };
            return (exports, generated_all);
        }
        let Some((package, submodules, attributes)) =
            self.lazy_attach_metadata(file, at, arguments, keywords)
        else {
            return (Vec::new(), false);
        };
        if package != self.files[file].module {
            return (Vec::new(), false);
        }
        let mut exports = Vec::new();
        let mut exported_names = BTreeSet::new();
        exported_names.extend(submodules);
        exported_names.extend(attributes.keys().cloned());
        for name in exported_names {
            if !stub_name_is_public(&name)
                || allowed
                    .as_ref()
                    .is_some_and(|allowed| !allowed.contains(&name))
            {
                continue;
            }
            if self.local(file, &name, END).is_some() {
                if let Some(export) = self.documented_member(file, &name) {
                    exports.push(Export {
                        kind: "lazy_export",
                        ..export
                    });
                }
                continue;
            }
            if let Some(owner) = attributes.get(&name) {
                let target_module = format!("{package}.{owner}");
                let Some(&target_file) = self.modules.get(target_module.as_str()) else {
                    self.scope_issue(
                        file,
                        at,
                        "unresolved_export",
                        format!("public export {name} could not be resolved"),
                    );
                    continue;
                };
                if !self.public_api_module_allowed(target_file) {
                    continue;
                }
                let target_all = self.runtime_all_names(target_file);
                if !self.runtime_allows(target_file, &name, target_all.as_ref()) {
                    continue;
                }
                if let Some(export) = self.documented_member(target_file, &name) {
                    exports.push(Export {
                        scope: file,
                        at,
                        kind: "lazy_export",
                        value: export.value,
                    });
                } else {
                    self.scope_issue(
                        file,
                        at,
                        "unresolved_export",
                        format!("public export {name} could not be resolved"),
                    );
                }
            } else {
                let target_module = format!("{package}.{name}");
                if let Some(&target_file) = self.modules.get(target_module.as_str()) {
                    exports.push(Export {
                        scope: file,
                        at,
                        kind: "lazy_export",
                        value: Value::Module(target_file),
                    });
                } else {
                    self.scope_issue(
                        file,
                        at,
                        "unresolved_export",
                        format!("public export {name} could not be resolved"),
                    );
                }
            }
        }
        (exports, generated_all)
    }

    fn attach_stub_exports(
        &mut self,
        file: ScopeId,
        _at: Location,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
    ) -> Option<Vec<Export>> {
        if arguments.len() != 2
            || !keywords.is_empty()
            || !matches!(&arguments[0].kind, ExpressionKind::Name(name)
                if name == "__name__" && self.local(file, "__name__", END).is_none())
            || !matches!(&arguments[1].kind, ExpressionKind::Name(name)
                if name == "__file__" && self.local(file, "__file__", END).is_none())
        {
            return None;
        }
        let module = self.files[file].module.clone();
        let project = self.discovery?;
        let stub = match project.public_api_stub_source(&module) {
            Ok(Some(stub)) => stub,
            Ok(None) => return None,
            Err(issue) => {
                self.issues.push(issue);
                return None;
            }
        };
        let facts = match skarmory_python::phase02::extract_with_project_wildcards(&stub.text) {
            Ok(facts) => facts,
            Err(error) => {
                self.issues.push(
                    Issue::new(
                        "unsupported_construct",
                        &stub.label,
                        format!("unable to resolve lazy stub: {}", error.message),
                    )
                    .at(error.location),
                );
                return None;
            }
        };
        if !stub_attach_imports_supported(&facts.body) {
            return None;
        }
        let (stub_has_all, stub_all) = stub_export_policy(&facts.body);
        if stub_has_all && stub_all.is_none() {
            return None;
        }
        let runtime_all =
            if self.has_runtime_all_boundary(file) && !self.generated_attach_stub_all(file) {
                Some(self.runtime_all_names(file)?)
            } else {
                None
            };
        let mut _declared = BTreeSet::new();
        let mut bindings = BTreeMap::new();
        let mut wildcard_import = false;
        collect_stub_bindings(
            &facts.body,
            "",
            &mut _declared,
            &mut bindings,
            &mut wildcard_import,
        );
        if wildcard_import {
            return None;
        }
        let mut exports = Vec::new();
        for (alias, binding) in bindings {
            if !stub_name_is_public(&alias)
                || stub_has_all
                    && !stub_all
                        .as_ref()
                        .is_some_and(|names| names.contains(&alias))
                || runtime_all
                    .as_ref()
                    .is_some_and(|names| !names.contains(&alias))
            {
                continue;
            }
            let StubBinding::Import(import) = binding else {
                // A declaration in the stub is not itself evidence that a
                // runtime object exists. attach_stub re-exports imports only.
                continue;
            };
            if import.level != 1
                || import.wildcard_member
                || import.member.as_deref() != Some(alias.as_str())
                || import.local.text != alias
            {
                return None;
            }
            if let Some(runtime_binding) = self.local(file, &alias, END) {
                if matches!(self.symbols[runtime_binding].binding, Binding::Import(_)) {
                    // The runtime import owns this alias. A stub cannot
                    // redirect it to a different implementation module.
                    continue;
                }
                if let Some(export) = self.documented_member(file, &alias) {
                    exports.push(Export {
                        kind: "lazy_export",
                        ..export
                    });
                } else {
                    self.scope_issue(
                        file,
                        _at,
                        "unresolved_export",
                        format!("public export {alias} could not be resolved"),
                    );
                }
                continue;
            }
            let imported_module = self.import_module(file, import)?;
            let member = import.member.as_deref()?;
            let target_file = *self.modules.get(imported_module.as_str())?;
            let target_all = self.runtime_all_names(target_file);
            if !self.public_api_module_allowed(target_file)
                || !self.runtime_allows(target_file, member, target_all.as_ref())
            {
                continue;
            }
            if let Some(export) = self.documented_member(target_file, member) {
                exports.push(Export {
                    scope: file,
                    at: import.local.at,
                    kind: "lazy_export",
                    value: export.value,
                });
            } else {
                self.scope_issue(
                    file,
                    import.local.at,
                    "unresolved_export",
                    format!("public export {alias} could not be resolved"),
                );
            }
        }
        Some(exports)
    }

    fn public_lazy_attach_provider(
        &self,
        file: ScopeId,
        at: Location,
        value: &Expression,
        method: &str,
    ) -> bool {
        let ExpressionKind::Call { function, .. } = &value.kind else {
            return false;
        };
        self.lazy_provider_member(file, function, at, "lazy_loader", method)
    }

    fn lazy_attach_metadata(
        &self,
        file: ScopeId,
        at: Location,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
    ) -> Option<LazyAttachMetadata> {
        if arguments.len() > 3
            || keywords.iter().any(|(name, _)| {
                !matches!(
                    name.as_str(),
                    "package_name" | "submodules" | "submod_attrs"
                )
            })
        {
            return None;
        }
        let argument = |name: &str, index: usize| -> Option<&Expression> {
            let keyword = keywords.iter().find(|(key, _)| key == name);
            if keywords.iter().filter(|(key, _)| key == name).count() > 1
                || keyword.is_some() && arguments.get(index).is_some()
            {
                return None;
            }
            keyword
                .map(|(_, value)| value)
                .or_else(|| arguments.get(index))
        };
        let package_expression = argument("package_name", 0)?;
        let package = match &package_expression.kind {
            ExpressionKind::Name(name)
                if name == "__name__" && self.local(file, "__name__", at).is_none() =>
            {
                self.files[file].module.clone()
            }
            ExpressionKind::Text(name) if valid_module_name(name) => name.clone(),
            _ => return None,
        };
        let submodules = match argument("submodules", 1) {
            None => Vec::new(),
            Some(expression) => expression_text_sequence(expression)?,
        };
        let attributes = match argument("submod_attrs", 2) {
            None => BTreeMap::new(),
            Some(expression) => expression_text_mapping(expression)?,
        };
        Some((package, submodules, attributes))
    }

    fn lazy_value_is_public(&self, value: &Value) -> bool {
        match value {
            Value::Callable(call) | Value::Coroutine(call) | Value::SourceProperty(call) => {
                !self.private_definition(call.target)
                    && self.public_api_module_allowed(
                        self.scopes[self.symbols[call.target].scope].file,
                    )
            }
            Value::Instance(class) => {
                !self.private_definition(*class)
                    && self.public_api_module_allowed(self.scopes[self.symbols[*class].scope].file)
            }
            Value::Module(file) => self.public_api_module_allowed(*file),
            Value::Alternatives(values) => {
                !values.is_empty() && values.iter().all(|value| self.lazy_value_is_public(value))
            }
            Value::Unknown | Value::OpaqueNamespace => false,
            _ => true,
        }
    }

    fn lazy_value_obeys_implementation_all(&mut self, value: &Value) -> bool {
        fn target(value: &Value) -> Option<SymbolId> {
            match value {
                Value::Callable(call) | Value::Coroutine(call) | Value::SourceProperty(call) => {
                    Some(call.target)
                }
                Value::Instance(class) => Some(*class),
                _ => None,
            }
        }
        match value {
            Value::Alternatives(values) => values
                .iter()
                .all(|value| self.lazy_value_obeys_implementation_all(value)),
            _ => {
                let Some(target) = target(value) else {
                    return true;
                };
                let symbol = &self.symbols[target];
                let file = self.scopes[symbol.scope].file;
                if symbol.scope != file || !self.has_runtime_all_boundary(file) {
                    return true;
                }
                let name = symbol.name.text.clone();
                let all = self.runtime_all_names(file);
                self.runtime_allows(file, &name, all.as_ref())
            }
        }
    }

    pub(super) fn retain_documentation_and_stubs(&mut self, initialization_edges: &[Vec<ScopeId>]) {
        let Some(project) = self.discovery else {
            return;
        };
        let (sources, issues) = project.public_api_sources();
        self.issues.extend(issues);
        let mut exports = self.documented_attributes(project);
        for source in sources {
            match source.kind {
                crate::preview_source::PublicApiFileKind::Documentation => {
                    if !documentation_path_allowed(&source.label) {
                        continue;
                    }
                    let markdown = source.label.ends_with(".md");
                    let references = documentation_references_for(&source.text, markdown);
                    let mut bindings = BTreeSet::new();
                    for target in references.objects {
                        bindings.extend(self.documented_target(&target));
                    }
                    if source.label.ends_with(".rst") {
                        for target in references.instance_calls {
                            bindings.extend(self.documented_instance_method(&target));
                        }
                    }
                    for suffix in references.object_suffixes {
                        let candidates = self.object_suffix_candidates(&suffix);
                        if candidates.len() == 1 {
                            bindings.extend(self.documented_target(candidates.first().unwrap()));
                        }
                    }
                    for (module, selections) in references.modules {
                        for selection in selections {
                            bindings.extend(self.documented_module(&module, &selection));
                        }
                    }
                    for (suffix, selections) in references.module_suffixes {
                        let candidates = self.module_suffix_candidates(&suffix);
                        if candidates.len() == 1 {
                            for selection in selections {
                                bindings.extend(
                                    self.documented_module(candidates.first().unwrap(), &selection),
                                );
                            }
                        }
                    }
                    for binding in bindings {
                        self.retain_documentation_reference(binding, &source.label);
                    }
                }
                crate::preview_source::PublicApiFileKind::Stub => {
                    if let Some(module) = source.module.as_deref() {
                        exports.extend(self.stub_exports(module, &source.label, &source.text));
                    }
                }
            }
        }
        self.retain_exports(exports, initialization_edges, "possible");
    }

    fn documented_instance_method(&mut self, target: &str) -> Option<SymbolId> {
        let (owner, member) = target.rsplit_once('.')?;
        let (module, alias) = owner.rsplit_once('.').unwrap_or((owner, owner));
        let file = *self.modules.get(module)?;
        if !self.public_api_module_allowed(file)
            || alias.starts_with('_')
            || member.starts_with('_')
            || self.scopes[file].open_wildcard
            || self.has_module_binding_write(file, alias)
            || self
                .module_member_write(module, alias, (file, END))
                .is_some()
            || self.has_runtime_all_boundary(file) && !self.runtime_all_names(file)?.contains(alias)
        {
            return None;
        }
        let binding = self.local(file, alias, END)?;
        if self.binding_depends_on_branch(binding, END) {
            return None;
        }
        let Binding::Variable(Some(value), before) = self.symbols[binding].binding else {
            return None;
        };
        let Value::Instance(class) = self.probe_identity(file, value, before) else {
            return None;
        };
        if self.private_definition(class) {
            return None;
        }
        let Value::Callable(invocation) =
            self.class_member_at(class, member, 0, Some((file, END)))?
        else {
            return None;
        };
        (matches!(self.symbols[invocation.target].binding, Binding::Definition(definition, _)
            if matches!(definition.kind, DefinitionKind::Function | DefinitionKind::Coroutine))
            && !self.private_definition(invocation.target))
        .then_some(invocation.target)
    }

    fn retain_documentation_reference(&mut self, binding: SymbolId, source: &str) {
        fn targets(value: &Value, output: &mut BTreeSet<SymbolId>) {
            match value {
                Value::Callable(invocation)
                | Value::SourceProperty(invocation)
                | Value::Coroutine(invocation) => {
                    output.insert(invocation.target);
                }
                Value::Alternatives(values) => {
                    for value in values {
                        targets(value, output);
                    }
                }
                _ => {}
            }
        }

        let file = self.scopes[self.symbols[binding].scope].file;
        let at = self.symbols[binding].name.at;
        if matches!(
            self.symbols[binding].binding,
            Binding::Variable(..) | Binding::Import(_)
        ) {
            self.read.insert(binding);
        }
        let value = self.binding(binding, END, 0);
        if matches!(value, Value::Unknown | Value::OpaqueNamespace) {
            self.scope_issue(
                file,
                at,
                "unresolved_export",
                "a documented member could not be resolved",
            );
            return;
        }
        let mut symbols = BTreeSet::new();
        targets(&value, &mut symbols);
        if symbols.is_empty() {
            symbols.insert(binding);
        }
        for symbol in symbols {
            if self.private_definition(symbol) {
                continue;
            }
            // A rendered declaration establishes possible use of that
            // symbol. It does not expose the class's entire public surface.
            self.edge(file, symbol, "api_docs_reference", "possible");
            self.documentation_sources
                .entry(symbol)
                .or_default()
                .insert(source.to_owned());
            #[cfg(test)]
            self.public_api_targets.insert(self.full_name(symbol));
        }
    }

    fn generated_attach_stub_all(&self, file: ScopeId) -> bool {
        self.scopes[file].body.iter().any(|statement| {
            let StatementKind::AssignUnpack { names, value } = &statement.kind else {
                return false;
            };
            names.len() == 3
                && names[0].text == "__getattr__"
                && names[2].text == "__all__"
                && self.proven_lazy_attach_unpack(file, statement).is_some()
                && self.public_lazy_attach_provider(file, statement.at, value, "attach_stub")
        })
    }

    fn documented_attributes(&mut self, project: &crate::preview_source::Project) -> Vec<Export> {
        let mut exports = Vec::new();
        let mut files_read = 0_usize;
        let mut total_bytes = 0_u64;
        for file in 0..self.files.len() {
            if !self.public_api_module_allowed(file) || self.has_runtime_all_boundary(file) {
                continue;
            }
            let has_module_data = self.scopes[file].names.values().any(|bindings| {
                bindings.last().is_some_and(|&binding| {
                    matches!(self.symbols[binding].binding, Binding::Variable(..))
                })
            });
            if !has_module_data {
                continue;
            }
            if files_read >= crate::preview_source::MAX_PUBLIC_API_FILES {
                self.issues.push(Issue::new(
                    "analysis_limit",
                    &self.files[file].path,
                    "public API source evidence exceeded 4096 files",
                ));
                break;
            }
            let text = match project.public_api_source_text(&self.files[file].path) {
                Ok(text) => text,
                Err(issue) => {
                    self.issues.push(issue);
                    continue;
                }
            };
            files_read += 1;
            total_bytes = total_bytes.saturating_add(text.len() as u64);
            if total_bytes > crate::preview_source::MAX_PUBLIC_API_TOTAL_BYTES {
                self.issues.push(Issue::new(
                    "analysis_limit",
                    &self.files[file].path,
                    "public API source evidence exceeded 12 MB",
                ));
                break;
            }
            let body = &self.scopes[file].body;
            let mut documented = Vec::new();
            for (index, statement) in body.iter().enumerate() {
                let StatementKind::Assign {
                    names,
                    value: Some(_),
                    ..
                } = &statement.kind
                else {
                    continue;
                };
                let following = body
                    .get(index + 1)
                    .and_then(|statement| match &statement.kind {
                        StatementKind::Evaluate(Expression {
                            kind: ExpressionKind::Text(text),
                            ..
                        }) => Some(text.as_str()),
                        _ => None,
                    });
                let evidence = attribute_documentation(&text, statement.at.line, following);
                if !evidence.documented || evidence.private {
                    continue;
                }
                documented.extend(names.iter().map(|name| name.text.clone()));
            }
            for name in documented {
                if let Some(export) = self.documented_member(file, &name) {
                    exports.push(export);
                }
            }
        }
        exports
    }

    fn stub_exports(&mut self, module: &str, label: &str, source: &str) -> Vec<Export> {
        let Some(&file) = self.modules.get(module) else {
            return Vec::new();
        };
        if !self.public_api_module_allowed(file) {
            return Vec::new();
        }
        let facts = match skarmory_python::phase02::extract_with_project_wildcards(source) {
            Ok(facts) => facts,
            Err(error) => {
                self.issues.push(
                    Issue::new(
                        "unsupported_construct",
                        label,
                        format!("unable to resolve public API stub: {}", error.message),
                    )
                    .at(error.location),
                );
                return Vec::new();
            }
        };
        let (stub_has_all, stub_all) = stub_export_policy(&facts.body);
        let runtime_all = if self.generated_attach_stub_all(file) {
            None
        } else {
            self.runtime_all_names(file)
        };
        let mut declared = BTreeSet::new();
        let mut bindings = BTreeMap::new();
        let mut wildcard_import = false;
        collect_stub_bindings(
            &facts.body,
            "",
            &mut declared,
            &mut bindings,
            &mut wildcard_import,
        );
        let mut exports = Vec::new();
        for name in declared {
            if !stub_name_is_public(&name)
                || stub_has_all
                    && !stub_all.as_ref().is_some_and(|names| {
                        names.contains(name.split('.').next().unwrap_or(&name))
                    })
            {
                continue;
            }
            let Some((top_name, _)) = name.split_once('.') else {
                if !self.runtime_allows(file, &name, runtime_all.as_ref()) {
                    continue;
                }
                if let Some(export) = self.documented_member(file, &name) {
                    exports.push(Export {
                        kind: "stub_declared",
                        ..export
                    });
                }
                continue;
            };
            if !self.runtime_allows(file, top_name, runtime_all.as_ref()) {
                continue;
            }
            if let Some(export) = self.documented_member(file, &name) {
                exports.push(Export {
                    kind: "stub_declared",
                    ..export
                });
            }
        }
        if wildcard_import {
            return exports;
        }
        for (alias, binding) in bindings {
            if !stub_name_is_public(&alias)
                || stub_has_all
                    && !stub_all
                        .as_ref()
                        .is_some_and(|names| names.contains(&alias))
                || !self.runtime_allows(file, &alias, runtime_all.as_ref())
            {
                continue;
            }
            let StubBinding::Import(import) = binding else {
                continue;
            };
            if !import.declares_export && !stub_has_all {
                continue;
            }
            let Some(imported_module) = self.import_module(file, import) else {
                continue;
            };
            let Some(member) = import.member.as_deref() else {
                continue;
            };
            let Some(&target_file) = self.modules.get(imported_module.as_str()) else {
                continue;
            };
            let target_all = self.runtime_all_names(target_file);
            if !self.public_api_module_allowed(target_file)
                || !self.runtime_allows(target_file, member, target_all.as_ref())
            {
                continue;
            }
            if let Some(export) = self.documented_member(target_file, member) {
                exports.push(Export {
                    scope: file,
                    at: import.local.at,
                    kind: "stub_declared",
                    value: export.value,
                });
            }
        }
        exports
    }

    pub(super) fn runtime_all_names(&mut self, file: ScopeId) -> Option<BTreeSet<String>> {
        let all = self.runtime_all_binding(file)?;
        self.runtime_all_names_from_binding(file, all, END)
    }

    pub(super) fn runtime_all_names_in_order(&mut self, file: ScopeId) -> Option<Vec<String>> {
        let all = self.runtime_all_binding(file)?;
        if !self.runtime_all_storage_is_stable(file) {
            return None;
        }
        let value = self.binding(all, END, 0);
        let mut names = Vec::new();
        collect_runtime_all_names_in_order(&value, &mut names).then_some(names)
    }

    pub(super) fn opaque_runtime_all_candidate_names(
        &mut self,
        file: ScopeId,
        all: SymbolId,
    ) -> Option<BTreeSet<String>> {
        self.imported_runtime_all_candidate_names(file, all, &mut BTreeSet::new())
    }

    fn imported_runtime_all_candidate_names(
        &mut self,
        file: ScopeId,
        all: SymbolId,
        visited: &mut BTreeSet<ScopeId>,
    ) -> Option<BTreeSet<String>> {
        if !visited.insert(file) || self.exposed_export_lists.contains(&file) {
            return None;
        }
        let Binding::Import(import) = self.symbols[all].binding else {
            return None;
        };
        if import.local.text != "__all__"
            || import.member.as_deref() != Some("__all__")
            || import.wildcard_member
        {
            return None;
        }
        let import_at = self.symbols[all].name.at;
        if self.scopes[file].body.iter().any(|statement| {
            let is_current_import = matches!(
                &statement.kind,
                StatementKind::Import(candidate)
                    if position(candidate.local.at) == position(import_at)
                        && candidate.local.text == "__all__"
            );
            !is_current_import && statement_mentions_name(statement, "__all__")
        }) {
            return None;
        }
        let target_module = self.import_module(file, import)?;
        let target_file = *self.modules.get(target_module.as_str())?;
        let target_all = self.runtime_all_binding(target_file)?;
        if self.runtime_all_storage_is_stable(target_file) {
            self.runtime_all_names_from_binding(target_file, target_all, END)
        } else {
            self.imported_runtime_all_candidate_names(target_file, target_all, visited)
        }
    }

    fn runtime_all_names_from_binding(
        &mut self,
        file: ScopeId,
        all: SymbolId,
        before: Location,
    ) -> Option<BTreeSet<String>> {
        if !self.runtime_all_storage_is_stable(file) {
            self.scope_issue(
                file,
                self.symbols[all].name.at,
                "opaque_exports",
                "runtime __all__ may be mutated or escape bounded analysis",
            );
            return None;
        }
        let value = self.binding(all, before, 0);
        let mut names = BTreeSet::new();
        if !collect_runtime_all_names(&value, &mut names) {
            self.scope_issue(
                file,
                self.symbols[all].name.at,
                "opaque_exports",
                "stub declarations cannot widen an unresolved runtime __all__",
            );
            return None;
        }
        Some(names)
    }

    fn runtime_all_storage_is_stable(&self, file: ScopeId) -> bool {
        !self.exposed_export_lists.contains(&file)
            && self.scopes[file]
                .body
                .iter()
                .all(|statement| runtime_all_statement_is_stable(statement, true, None))
    }

    fn runtime_allows(&self, file: ScopeId, name: &str, all: Option<&BTreeSet<String>>) -> bool {
        if !self.has_runtime_all_boundary(file) {
            return true;
        }
        all.is_some_and(|names| names.contains(name))
    }

    fn runtime_all_binding(&self, file: ScopeId) -> Option<SymbolId> {
        self.runtime_all_binding_before(file, END)
    }

    fn runtime_all_binding_before(&self, file: ScopeId, before: Location) -> Option<SymbolId> {
        self.local(file, "__all__", before)
            .filter(|&binding| !matches!(self.symbols[binding].binding, Binding::Deleted))
            .filter(|&binding| {
                let Binding::Variable(None, at) = self.symbols[binding].binding else {
                    return true;
                };
                !self.scopes[file].body.iter().any(|statement| {
                    position(statement.at) == position(at)
                        && matches!(
                            &statement.kind,
                            StatementKind::Assign {
                                names,
                                value: None,
                                annotation: Some(_),
                            } if names.iter().any(|name| name.text == "__all__")
                        )
                })
            })
    }

    fn has_runtime_all_boundary(&self, file: ScopeId) -> bool {
        self.runtime_all_binding(file).is_some()
    }

    fn documented_module(&self, module: &str, selection: &ModuleSelection) -> Vec<SymbolId> {
        let Some(&file) = self.modules.get(module) else {
            return Vec::new();
        };
        if !self.public_api_module_allowed(file) || self.has_runtime_all_boundary(file) {
            return Vec::new();
        }
        let names: Vec<_> = self.scopes[file]
            .names
            .keys()
            .map(|name| (*name).to_owned())
            .collect();
        let mut bindings = Vec::new();
        for name in names {
            let selected = match &selection.members {
                Some(members) => members.contains(&name),
                None => {
                    let documented =
                        selection.show_undocumented || self.member_has_docstring(file, &name);
                    let filtered = selection.explicit_all_members
                        || selection.filters.as_ref().is_none_or(|filters| {
                            if filters.is_empty() {
                                return true;
                            }
                            let mut included = filters.iter().any(|filter| !filter.include);
                            for filter in filters {
                                if filter.pattern.is_match(&name) {
                                    included = filter.include;
                                }
                            }
                            included
                        });
                    documented && filtered
                }
            };
            if selection.excluded.contains(&name) || !selected {
                continue;
            }
            bindings.extend(self.public_member_binding(file, &name));
        }
        bindings
    }

    fn member_has_docstring(&self, file: ScopeId, name: &str) -> bool {
        self.local(file, name, END)
            .is_some_and(|binding| self.definition_docstring(binding))
    }

    fn definition_docstring(&self, binding: SymbolId) -> bool {
        let Binding::Definition(definition, _) = self.symbols[binding].binding else {
            return false;
        };
        definition.body.first().is_some_and(|statement| {
            matches!(
                &statement.kind,
                StatementKind::Evaluate(Expression {
                    kind: ExpressionKind::Text(text),
                    ..
                }) if !text.trim().is_empty()
            )
        })
    }

    fn object_suffix_candidates(&self, suffix: &str) -> BTreeSet<String> {
        let parts: Vec<_> = suffix.split('.').collect();
        let mut candidates = BTreeSet::new();
        for split in 1..parts.len() {
            let module_suffix = parts[..split].join(".");
            let object_path = parts[split..].join(".");
            let ending = format!(".{module_suffix}");
            for module in self
                .modules
                .keys()
                .filter(|module| module.ends_with(&ending))
            {
                candidates.insert(format!("{module}.{object_path}"));
            }
        }
        candidates
    }

    fn module_suffix_candidates(&self, suffix: &str) -> BTreeSet<String> {
        let ending = format!(".{suffix}");
        self.modules
            .keys()
            .filter(|module| module.ends_with(&ending))
            .map(|module| (*module).to_owned())
            .collect()
    }

    fn documented_target(&mut self, target: &str) -> Option<SymbolId> {
        let (module, file) = self
            .modules
            .iter()
            .filter(|(module, _)| {
                target == **module
                    || target
                        .strip_prefix(**module)
                        .is_some_and(|suffix| suffix.starts_with('.'))
            })
            .max_by_key(|(module, _)| module.len())?;
        let module = (*module).to_owned();
        let file = *file;
        if !self.public_api_module_allowed(file) {
            return None;
        }
        let suffix = target.strip_prefix(&module)?;
        let suffix = suffix.strip_prefix('.')?;
        if self.has_runtime_all_boundary(file) {
            // A literal module export list may expose a class, whose documented
            // public members remain part of that class's API. Other docs must
            // not widen the module boundary or expose an unlisted object.
            let mut parts = suffix.split('.');
            let class = parts.next()?;
            if parts.next().is_none() || parts.next().is_some() {
                return None;
            }
            if !self.runtime_all_names(file)?.contains(class) {
                return None;
            }
        }
        self.public_member_binding(file, suffix)
    }

    fn documented_member(&mut self, file: ScopeId, path: &str) -> Option<Export> {
        let binding = self.public_member_binding(file, path)?;
        let symbol = &self.symbols[binding];
        let at = symbol.name.at;
        if matches!(symbol.binding, Binding::Variable(..) | Binding::Import(_)) {
            self.read.insert(binding);
        }
        let value = self.binding(binding, END, 0);
        Some(Export {
            scope: file,
            at,
            kind: "documented_attribute",
            value,
        })
    }

    fn public_member_binding(&self, file: ScopeId, path: &str) -> Option<SymbolId> {
        let parts: Vec<_> = path.split('.').collect();
        if parts.is_empty() || parts.len() > 2 || parts.iter().any(|part| part.starts_with('_')) {
            return None;
        }
        let mut scope = file;
        let mut binding = self.local(scope, parts[0], END)?;
        if self.private_definition(binding) {
            return None;
        }
        if let [_, member] = parts.as_slice() {
            let Binding::Definition(definition, class_scope) = self.symbols[binding].binding else {
                return None;
            };
            if definition.kind != DefinitionKind::Class
                || member.starts_with('_')
                || self.private_docstring(&definition.body)
            {
                return None;
            }
            scope = class_scope;
            binding = self.local(scope, member, END)?;
            if self.private_definition(binding) {
                return None;
            }
        }
        (!matches!(self.symbols[binding].binding, Binding::Deleted)).then_some(binding)
    }

    fn private_definition(&self, binding: SymbolId) -> bool {
        let Binding::Definition(definition, _) = self.symbols[binding].binding else {
            return false;
        };
        self.private_docstring(&definition.body)
    }

    fn private_docstring(&self, body: &[Statement]) -> bool {
        body.first().is_some_and(|statement| {
            matches!(
                &statement.kind,
                StatementKind::Evaluate(Expression {
                    kind: ExpressionKind::Text(text),
                    ..
                }) if text.contains(":meta private:") || text.contains("@private")
            )
        })
    }

    fn public_api_module_allowed(&self, file: usize) -> bool {
        if !self.files[file].is_runtime_module() {
            return false;
        }
        let module = &self.files[file].module;
        if module
            .split('.')
            .any(|part| part.starts_with('_') || matches!(part, "test" | "tests" | "testing"))
        {
            return false;
        }
        let path = Path::new(&self.files[file].path);
        let ignored = [
            "test",
            "tests",
            "testing",
            "script",
            "scripts",
            "tools",
            "benchmark",
            "benchmarks",
            "example",
            "examples",
        ];
        if path.components().any(|component| {
            component
                .as_os_str()
                .to_str()
                .is_some_and(|part| ignored.contains(&part))
        }) {
            return false;
        }
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name != "__main__.py")
    }
}

enum StubBinding<'a> {
    Import(&'a Import),
    Definition,
}

fn collect_stub_bindings<'a>(
    body: &'a [Statement],
    prefix: &str,
    declared: &mut BTreeSet<String>,
    bindings: &mut BTreeMap<String, StubBinding<'a>>,
    wildcard_import: &mut bool,
) {
    for statement in body {
        match &statement.kind {
            StatementKind::Define(definition) => {
                let name = if prefix.is_empty() {
                    definition.name.text.clone()
                } else {
                    format!("{prefix}.{}", definition.name.text)
                };
                if !definition.name.text.starts_with('_') && !private_docstring(&definition.body) {
                    declared.insert(name.clone());
                    if prefix.is_empty() {
                        bindings.insert(name, StubBinding::Definition);
                    }
                }
                if definition.kind == DefinitionKind::Class {
                    let class_prefix = if prefix.is_empty() {
                        definition.name.text.clone()
                    } else {
                        format!("{prefix}.{}", definition.name.text)
                    };
                    collect_stub_bindings(
                        &definition.body,
                        &class_prefix,
                        declared,
                        bindings,
                        wildcard_import,
                    );
                }
            }
            StatementKind::Import(import) if prefix.is_empty() => {
                bindings.insert(import.local.text.clone(), StubBinding::Import(import));
            }
            StatementKind::ProjectWildcardImport { .. }
            | StatementKind::ProviderWildcardImport(_) => {
                *wildcard_import = true;
                bindings.clear();
            }
            StatementKind::Assign { names, .. } | StatementKind::AssignUnpack { names, .. } => {
                for name in names {
                    if name.text == "__all__" {
                        continue;
                    }
                    let full = if prefix.is_empty() {
                        name.text.clone()
                    } else {
                        format!("{prefix}.{}", name.text)
                    };
                    if !name.text.starts_with('_') {
                        declared.insert(full.clone());
                    }
                    if prefix.is_empty() {
                        bindings.insert(full, StubBinding::Definition);
                    }
                }
            }
            StatementKind::If {
                body, otherwise, ..
            } if prefix.is_empty() => {
                collect_stub_bindings(body, prefix, declared, bindings, wildcard_import);
                collect_stub_bindings(otherwise, prefix, declared, bindings, wildcard_import);
            }
            _ => {}
        }
    }
}

fn stub_attach_imports_supported(body: &[Statement]) -> bool {
    body.iter().all(|statement| match &statement.kind {
        StatementKind::Import(import) => {
            import.level == 1
                && !import.wildcard_member
                && import.member.as_deref().is_some_and(|member| {
                    import.local.text == member
                        && !member.starts_with('_')
                        && stub_name_is_public(member)
                })
        }
        StatementKind::ProviderWildcardImport(_) | StatementKind::ProjectWildcardImport { .. } => {
            false
        }
        StatementKind::If {
            body, otherwise, ..
        } => stub_attach_imports_supported(body) && stub_attach_imports_supported(otherwise),
        _ => true,
    })
}

fn private_docstring(body: &[Statement]) -> bool {
    body.first().is_some_and(|statement| {
        matches!(
            &statement.kind,
            StatementKind::Evaluate(Expression {
                kind: ExpressionKind::Text(text),
                ..
            }) if text.contains(":meta private:") || text.contains("@private")
        )
    })
}

fn stub_name_is_public(name: &str) -> bool {
    name.split('.')
        .all(|part| !part.is_empty() && !part.starts_with('_'))
}

fn stub_export_policy(body: &[Statement]) -> (bool, Option<BTreeSet<String>>) {
    let mut found = false;
    let mut names = None;
    fn inspect(body: &[Statement], found: &mut bool, names: &mut Option<BTreeSet<String>>) {
        for statement in body {
            match &statement.kind {
                StatementKind::Define(_) => continue,
                StatementKind::Assign {
                    names: assigned,
                    value,
                    ..
                } if assigned.iter().any(|name| name.text == "__all__") => {
                    *found = true;
                    *names = value.as_ref().and_then(expression_export_names);
                }
                StatementKind::Import(import) if import.local.text == "__all__" => {
                    *found = true;
                    *names = None;
                }
                StatementKind::Evaluate(expression) if expression_mentions_all(expression) => {
                    *found = true;
                    let ExpressionKind::Call {
                        function,
                        arguments,
                        ..
                    } = &expression.kind
                    else {
                        *names = None;
                        continue;
                    };
                    let ExpressionKind::Member(receiver, method) = &function.kind else {
                        *names = None;
                        continue;
                    };
                    if !matches!(&receiver.kind, ExpressionKind::Name(name) if name == "__all__") {
                        *names = None;
                        continue;
                    }
                    let Some(current) = names.as_mut() else {
                        continue;
                    };
                    if method == "append" && arguments.len() == 1 {
                        if let ExpressionKind::Text(value) = &arguments[0].kind {
                            current.insert(value.clone());
                        } else {
                            *names = None;
                        }
                    } else if method == "extend" && arguments.len() == 1 {
                        if let Some(extra) = expression_export_names(&arguments[0]) {
                            current.extend(extra);
                        } else {
                            *names = None;
                        }
                    } else {
                        *names = None;
                    }
                }
                StatementKind::If {
                    body, otherwise, ..
                } => {
                    inspect(body, found, names);
                    inspect(otherwise, found, names);
                }
                _ => {}
            }
        }
    }
    inspect(body, &mut found, &mut names);
    (found, names)
}

fn expression_export_names(expression: &Expression) -> Option<BTreeSet<String>> {
    let ExpressionKind::Sequence { items, .. } = &expression.kind else {
        return None;
    };
    items
        .iter()
        .map(|item| match &item.kind {
            ExpressionKind::Text(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

fn expression_mentions_all(expression: &Expression) -> bool {
    expression_mentions_name(expression, "__all__")
}

pub(super) fn expression_mentions_name(expression: &Expression, wanted: &str) -> bool {
    match &expression.kind {
        ExpressionKind::Name(name) => name == wanted,
        ExpressionKind::NamedAssignment { name, value } => {
            name.text == wanted || expression_mentions_name(value, wanted)
        }
        ExpressionKind::Member(value, _) => expression_mentions_name(value, wanted),
        ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } => {
            expression_mentions_name(function, wanted)
                || arguments
                    .iter()
                    .any(|value| expression_mentions_name(value, wanted))
                || keywords
                    .iter()
                    .any(|(_, value)| expression_mentions_name(value, wanted))
        }
        ExpressionKind::SingleArgumentExpansion {
            function,
            arguments,
            keywords,
        } => {
            expression_mentions_name(function, wanted)
                || arguments
                    .iter()
                    .any(|value| expression_mentions_name(value, wanted))
                || keywords
                    .iter()
                    .any(|(_, value)| expression_mentions_name(value, wanted))
        }
        ExpressionKind::ForwardingCall {
            function,
            positional,
            keywords,
        } => {
            expression_mentions_name(function, wanted)
                || expression_mentions_name(positional, wanted)
                || expression_mentions_name(keywords, wanted)
        }
        ExpressionKind::KeywordMappingCall {
            function,
            arguments,
            mapping,
        } => {
            expression_mentions_name(function, wanted)
                || arguments
                    .iter()
                    .any(|value| expression_mentions_name(value, wanted))
                || expression_mentions_name(mapping, wanted)
        }
        ExpressionKind::RepeatedKeywordCall {
            function,
            arguments,
        } => {
            expression_mentions_name(function, wanted)
                || arguments
                    .iter()
                    .any(|value| expression_mentions_name(value, wanted))
        }
        ExpressionKind::FormattedString(values)
        | ExpressionKind::Sequence { items: values, .. }
        | ExpressionKind::SetLiteral(values)
        | ExpressionKind::OpaquePublicExportUpdate(values)
        | ExpressionKind::Dictionary(values)
        | ExpressionKind::Boolean { values, .. }
        | ExpressionKind::Addition(values)
        | ExpressionKind::Divide(values)
        | ExpressionKind::RegistryProduct(values)
        | ExpressionKind::BitwiseUnion(values)
        | ExpressionKind::PercentFormat(values)
        | ExpressionKind::SuffixSlice(values)
        | ExpressionKind::PrefixSlice(values)
        | ExpressionKind::Operands(values) => values
            .iter()
            .any(|value| expression_mentions_name(value, wanted)),
        ExpressionKind::IntegerHexFormat { value, .. }
        | ExpressionKind::StringConversion { value, .. }
        | ExpressionKind::StaticStringFormat { value, .. }
        | ExpressionKind::IdentityDefaultLambda(value)
        | ExpressionKind::ExceptionMatcher(value)
        | ExpressionKind::DeferredLambda(value)
        | ExpressionKind::Not(value)
        | ExpressionKind::Await(value) => expression_mentions_name(value, wanted),
        ExpressionKind::ExpandedSequence(items) => items
            .iter()
            .any(|item| expression_mentions_name(&item.value, wanted)),
        ExpressionKind::ExpandedDictionary(items) => items
            .iter()
            .flat_map(DictionaryElement::expressions)
            .any(|value| expression_mentions_name(value, wanted)),
        ExpressionKind::Comprehension {
            iterators,
            elements,
            ..
        } => {
            iterators.iter().any(|iterator| {
                expression_mentions_name(&iterator.iterable, wanted)
                    || iterator
                        .filters
                        .iter()
                        .any(|value| expression_mentions_name(value, wanted))
            }) || elements
                .iter()
                .any(|value| expression_mentions_name(value, wanted))
        }
        ExpressionKind::Subscript { value, index } => {
            expression_mentions_name(value, wanted) || expression_mentions_name(index, wanted)
        }
        ExpressionKind::SliceRead { receiver, bounds } => {
            expression_mentions_name(receiver, wanted)
                || bounds
                    .expressions()
                    .any(|value| expression_mentions_name(value, wanted))
        }
        ExpressionKind::Conditional {
            test,
            body,
            otherwise,
        } => {
            expression_mentions_name(test, wanted)
                || expression_mentions_name(body, wanted)
                || expression_mentions_name(otherwise, wanted)
        }
        ExpressionKind::Membership {
            element, container, ..
        } => {
            expression_mentions_name(element, wanted) || expression_mentions_name(container, wanted)
        }
        ExpressionKind::Compare { left, right, .. }
        | ExpressionKind::AugmentedAssignment { left, right, .. }
        | ExpressionKind::OrderingComparison { left, right, .. } => {
            expression_mentions_name(left, wanted) || expression_mentions_name(right, wanted)
        }
        ExpressionKind::ComparisonChain { first, rest } => {
            expression_mentions_name(first, wanted)
                || rest
                    .iter()
                    .any(|(_, operand)| expression_mentions_name(operand, wanted))
        }
        ExpressionKind::IterationVariable(_)
        | ExpressionKind::Text(_)
        | ExpressionKind::Bool(_)
        | ExpressionKind::None
        | ExpressionKind::Scalar(_)
        | ExpressionKind::ConstantLambda
        | ExpressionKind::NullaryConstantLambda
        | ExpressionKind::IdentityLambda
        | ExpressionKind::SecondArgumentIdentityLambda
        | ExpressionKind::VariadicIdentityFactoryLambda
        | ExpressionKind::IdentityDecoratorLambda
        | ExpressionKind::DeferredBoolLambda
        | ExpressionKind::DeferredCallbackLambda
        | ExpressionKind::EmptyListComprehension
        | ExpressionKind::RegistryDeferredLambda
        | ExpressionKind::LiteralTextSet(_)
        | ExpressionKind::TryOutcome => false,
    }
}

fn runtime_all_statement_is_stable(
    statement: &Statement,
    module_execution: bool,
    lazy_guard: Option<&str>,
) -> bool {
    let mentions = |expression: &Expression| expression_mentions_name(expression, "__all__");
    match &statement.kind {
        StatementKind::Assign {
            names,
            value,
            annotation,
        } => {
            let assigns_all = names.iter().any(|name| name.text == "__all__");
            if assigns_all {
                module_execution
                    && names.len() == 1
                    && names[0].text == "__all__"
                    && annotation.as_ref().is_none_or(|value| !mentions(value))
                    && value.as_ref().is_none_or(|value| {
                        expression_text_sequence(value).is_some() && !mentions(value)
                    })
            } else {
                value.as_ref().is_none_or(|value| !mentions(value))
                    && annotation.as_ref().is_none_or(|value| !mentions(value))
            }
        }
        StatementKind::AssignUnpack { names, value }
        | StatementKind::GuardedLazyUnpack { names, value, .. } => {
            !names.iter().any(|name| name.text == "__all__") && !mentions(value)
        }
        StatementKind::Define(definition) => {
            if definition
                .decorators
                .iter()
                .chain(&definition.defaults)
                .chain(&definition.annotations)
                .chain(&definition.bases)
                .any(mentions)
            {
                return false;
            }
            let guard = (definition.name.text == "__getattr__"
                && definition.simple_positional_parameters
                && definition.parameters.len() == 1)
                .then(|| definition.parameters[0].text.as_str());
            definition
                .body
                .iter()
                .all(|statement| runtime_all_statement_is_stable(statement, false, guard))
        }
        StatementKind::If {
            test,
            body,
            otherwise,
        } => {
            let guard_is_safe = lazy_guard.is_some_and(|parameter| {
                matches!(&test.kind,
                    ExpressionKind::Membership {
                        element, container, contains: true
                    } if matches!(&element.kind, ExpressionKind::Name(name) if name == parameter)
                        && matches!(&container.kind, ExpressionKind::Name(name) if name == "__all__"))
            });
            (!mentions(test) || guard_is_safe)
                && body.iter().chain(otherwise).all(|statement| {
                    runtime_all_statement_is_stable(statement, module_execution, None)
                })
        }
        StatementKind::Evaluate(expression) => {
            let ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } = &expression.kind
            else {
                return !mentions(expression);
            };
            let ExpressionKind::Member(receiver, method) = &function.kind else {
                return !mentions(expression);
            };
            if !matches!(&receiver.kind, ExpressionKind::Name(name) if name == "__all__")
                || !matches!(method.as_str(), "append" | "extend")
                || !module_execution
                || !keywords.is_empty()
                || arguments.len() != 1
            {
                return !mentions(expression);
            }
            if method == "append" {
                matches!(arguments[0].kind, ExpressionKind::Text(_))
            } else {
                expression_text_sequence(&arguments[0]).is_some()
            }
        }
        _ => !statement_mentions_name(statement, "__all__"),
    }
}

pub(super) fn statement_mentions_name(statement: &Statement, wanted: &str) -> bool {
    let mentions = |expression: &Expression| expression_mentions_name(expression, wanted);
    let suite_mentions = |body: &[Statement]| {
        body.iter()
            .any(|statement| statement_mentions_name(statement, wanted))
    };
    match &statement.kind {
        StatementKind::Define(definition) => {
            definition.name.text == wanted
                || definition
                    .decorators
                    .iter()
                    .chain(&definition.defaults)
                    .chain(&definition.annotations)
                    .chain(&definition.bases)
                    .any(mentions)
                || suite_mentions(&definition.body)
        }
        StatementKind::TypeAlias { name, .. } => name.text == wanted,
        StatementKind::Import(import) => import.local.text == wanted,
        StatementKind::ProviderWildcardImport(_) | StatementKind::ProjectWildcardImport { .. } => {
            true
        }
        StatementKind::OptionalProjectClassFallback { fallback, .. } => suite_mentions(fallback),
        StatementKind::GuardedProjectImport {
            import,
            fallback,
            otherwise,
            ..
        } => {
            statement_mentions_name(import, wanted)
                || suite_mentions(fallback)
                || suite_mentions(otherwise)
        }
        StatementKind::GuardedEventLoopRun { run, handler } => mentions(run) || mentions(handler),
        StatementKind::Assign {
            names,
            value,
            annotation,
        } => {
            names.iter().any(|name| name.text == wanted)
                || value.as_ref().is_some_and(mentions)
                || annotation.as_ref().is_some_and(mentions)
        }
        StatementKind::AssignUnpack { names, value }
        | StatementKind::GuardedLazyUnpack { names, value, .. } => {
            names.iter().any(|name| name.text == wanted) || mentions(value)
        }
        StatementKind::AssignDjangoSettings { environment, value } => {
            mentions(environment) || mentions(value)
        }
        StatementKind::SetGlobalName { name, value }
        | StatementKind::SetClassGlobal { name, value }
        | StatementKind::SetNonlocalName { name, value } => name.text == wanted || mentions(value),
        StatementKind::DjangoSettingsGlobalCall(value)
        | StatementKind::DiscardedComprehension(value)
        | StatementKind::Evaluate(value) => mentions(value),
        StatementKind::EditDjangoBackendList { receiver, edit } => {
            mentions(receiver) || edit.value().is_some_and(mentions)
        }
        StatementKind::DeleteName(name) => name.text == wanted,
        StatementKind::LiteralRouteLoop {
            path,
            last,
            registration,
        } => path.text == wanted || mentions(last) || mentions(registration),
        StatementKind::LiteralReceiverLoop {
            target,
            values,
            call,
        } => target.text == wanted || values.iter().any(mentions) || mentions(call),
        StatementKind::CallbackRegistryLoop {
            target,
            registry,
            call,
        } => target.text == wanted || mentions(registry) || mentions(call),
        StatementKind::DeferredRecordMutationLoop {
            names,
            receiver,
            mapping,
            setter,
        } => {
            names.iter().any(|name| name.text == wanted)
                || mentions(receiver)
                || mentions(mapping)
                || mentions(setter)
        }
        StatementKind::ModuleSubclassLoop {
            target,
            module,
            class_test,
            subclass_test,
            base,
            result,
        } => {
            target.text == wanted
                || [module, class_test, subclass_test, base, result]
                    .iter()
                    .any(|value| mentions(value))
        }
        StatementKind::ModuleSubclassYield {
            targets,
            module,
            base,
            builtins,
        } => {
            targets.iter().any(|name| name.text == wanted)
                || mentions(module)
                || mentions(base)
                || builtins.iter().any(mentions)
        }
        StatementKind::DirectorySuffixYield {
            target,
            receiver,
            directory,
            prefix,
            ..
        } => target.text == wanted || mentions(receiver) || mentions(directory) || mentions(prefix),
        StatementKind::WriteAttribute {
            receiver, value, ..
        } => mentions(receiver) || value.as_ref().is_some_and(mentions),
        StatementKind::ForwardSuperInit {
            super_name,
            positional,
            keywords,
        } => mentions(super_name) || mentions(positional) || mentions(keywords),
        StatementKind::If {
            test,
            body,
            otherwise,
        }
        | StatementKind::While {
            test,
            body,
            otherwise,
        } => mentions(test) || suite_mentions(body) || suite_mentions(otherwise),
        StatementKind::TryImportError {
            body,
            handler,
            otherwise,
            optional_matcher,
            ..
        } => {
            optional_matcher.as_deref().is_some_and(mentions)
                || suite_mentions(body)
                || suite_mentions(handler)
                || suite_mentions(otherwise)
        }
        StatementKind::With { items, body } => {
            items.iter().any(|(item, target)| {
                mentions(item) || target.as_ref().is_some_and(|n| n.text == wanted)
            }) || suite_mentions(body)
        }
        StatementKind::Return(value) | StatementKind::Raise(value) => {
            value.as_ref().is_some_and(mentions)
        }
        StatementKind::Assert(value) => mentions(value),
        StatementKind::WriteDictionaryEntry {
            mapping,
            key,
            value,
        } => mentions(mapping) || mentions(key) || value.as_ref().is_some_and(mentions),
        StatementKind::WriteModuleEntry { mapping, value, .. } => {
            mentions(mapping) || value.as_ref().is_some_and(mentions)
        }
        StatementKind::RegistryLoop {
            targets,
            sequence,
            body,
        } => {
            targets.iter().any(|name| name.text == wanted)
                || mentions(sequence)
                || suite_mentions(body)
        }
        StatementKind::RegistryBreak | StatementKind::RegistryContinue => false,
        StatementKind::AugmentRegistryAttribute { receiver, .. } => mentions(receiver),
        StatementKind::WriteCeleryConfigEntry {
            mapping,
            key,
            value,
        } => mentions(mapping) || mentions(key) || value.as_ref().is_some_and(mentions),
    }
}

fn statement_evaluates_export_name(statement: &Statement, names: &BTreeSet<&str>) -> bool {
    fn mentions(expression: &Expression, names: &BTreeSet<&str>) -> bool {
        names
            .iter()
            .any(|name| expression_mentions_name(expression, name))
    }
    fn suite_mentions(body: &[Statement], names: &BTreeSet<&str>) -> bool {
        body.iter()
            .any(|statement| statement_evaluates_export_name(statement, names))
    }

    match &statement.kind {
        StatementKind::Assign {
            names: assigned,
            value,
            annotation,
        } => {
            assigned
                .iter()
                .any(|name| names.contains(name.text.as_str()))
                || value.as_ref().is_some_and(|value| mentions(value, names))
                || annotation
                    .as_ref()
                    .is_some_and(|value| mentions(value, names))
        }
        StatementKind::AssignUnpack {
            names: assigned,
            value,
        }
        | StatementKind::GuardedLazyUnpack {
            names: assigned,
            value,
            ..
        } => {
            assigned
                .iter()
                .any(|name| names.contains(name.text.as_str()))
                || mentions(value, names)
        }
        StatementKind::Define(definition) => {
            definition.name.text == "__getattr__"
                || definition
                    .decorators
                    .iter()
                    .any(|value| mentions(value, names))
                || definition
                    .defaults
                    .iter()
                    .any(|value| mentions(value, names))
                || definition
                    .annotations
                    .iter()
                    .any(|value| mentions(value, names))
                || definition.bases.iter().any(|value| mentions(value, names))
        }
        StatementKind::Import(import) => names.contains(import.local.text.as_str()),
        StatementKind::ProviderWildcardImport(_) | StatementKind::ProjectWildcardImport { .. } => {
            true
        }
        StatementKind::If {
            test,
            body,
            otherwise,
        } => {
            mentions(test, names) || suite_mentions(body, names) || suite_mentions(otherwise, names)
        }
        StatementKind::With { items, body } => {
            items.iter().any(|(item, target)| {
                mentions(item, names)
                    || target
                        .as_ref()
                        .is_some_and(|name| names.contains(name.text.as_str()))
            }) || suite_mentions(body, names)
        }
        StatementKind::RegistryLoop {
            targets,
            sequence,
            body,
        } => {
            targets
                .iter()
                .any(|target| names.contains(target.text.as_str()))
                || mentions(sequence, names)
                || suite_mentions(body, names)
        }
        StatementKind::DeleteName(name) => names.contains(name.text.as_str()),
        StatementKind::Evaluate(value)
        | StatementKind::DiscardedComprehension(value)
        | StatementKind::DjangoSettingsGlobalCall(value) => mentions(value, names),
        StatementKind::WriteAttribute {
            receiver, value, ..
        } => {
            mentions(receiver, names) || value.as_ref().is_some_and(|value| mentions(value, names))
        }
        StatementKind::WriteDictionaryEntry {
            mapping,
            key,
            value,
        } => {
            mentions(mapping, names)
                || mentions(key, names)
                || value.as_ref().is_some_and(|value| mentions(value, names))
        }
        StatementKind::WriteModuleEntry { mapping, value, .. } => {
            mentions(mapping, names) || value.as_ref().is_some_and(|value| mentions(value, names))
        }
        StatementKind::AssignDjangoSettings { environment, value } => {
            mentions(environment, names) || mentions(value, names)
        }
        StatementKind::SetGlobalName { name, value }
        | StatementKind::SetClassGlobal { name, value }
        | StatementKind::SetNonlocalName { name, value } => {
            names.contains(name.text.as_str()) || mentions(value, names)
        }
        StatementKind::Return(value) | StatementKind::Raise(value) => {
            value.as_ref().is_some_and(|value| mentions(value, names))
        }
        StatementKind::Assert(value) => mentions(value, names),
        _ => false,
    }
}

fn collect_runtime_all_names(value: &Value, names: &mut BTreeSet<String>) -> bool {
    match value {
        Value::Sequence(values) => {
            for value in values {
                let Value::Text(name) = value else {
                    return false;
                };
                names.insert(name.clone());
            }
            true
        }
        Value::Alternatives(values) => values
            .iter()
            .all(|value| collect_runtime_all_names(value, names)),
        _ => false,
    }
}

fn collect_runtime_all_names_in_order(value: &Value, names: &mut Vec<String>) -> bool {
    match value {
        Value::Sequence(values) => {
            for value in values {
                let Value::Text(name) = value else {
                    return false;
                };
                names.push(name.clone());
            }
            true
        }
        Value::Alternatives(values) => {
            let mut alternatives = Vec::new();
            for value in values {
                let mut branch = Vec::new();
                if !collect_runtime_all_names_in_order(value, &mut branch) {
                    return false;
                }
                alternatives.extend(branch);
            }
            let mut seen = BTreeSet::new();
            names.extend(
                alternatives
                    .into_iter()
                    .filter(|name| seen.insert(name.clone())),
            );
            true
        }
        _ => false,
    }
}

fn expression_text_sequence(expression: &Expression) -> Option<Vec<String>> {
    let items = match &expression.kind {
        ExpressionKind::Sequence { items, .. } => items
            .iter()
            .map(|item| match &item.kind {
                ExpressionKind::Text(value) => Some(value.clone()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?,
        ExpressionKind::LiteralTextSet(items) => items.clone(),
        _ => return None,
    };
    Some(items)
}

fn expression_text_mapping(expression: &Expression) -> Option<BTreeMap<String, String>> {
    let ExpressionKind::Dictionary(items) = &expression.kind else {
        return None;
    };
    let (pairs, remainder) = items.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let mut owners = Vec::<(String, Vec<String>)>::new();
    for [key, value] in pairs {
        let ExpressionKind::Text(owner) = &key.kind else {
            return None;
        };
        if !valid_module_name(owner) {
            return None;
        }
        let names = expression_text_sequence(value)?;
        for name in &names {
            if !skarmory_python::simple_name(name) {
                return None;
            }
        }
        if let Some((_, previous)) = owners.iter_mut().find(|(previous, _)| previous == owner) {
            *previous = names;
        } else {
            owners.push((owner.clone(), names));
        }
    }
    let mut mapping = BTreeMap::new();
    for (owner, names) in owners {
        for name in names {
            mapping.insert(name, owner.clone());
        }
    }
    Some(mapping)
}

fn valid_module_name(name: &str) -> bool {
    !name.starts_with('.')
        && name
            .split('.')
            .all(|part| !part.is_empty() && skarmory_python::simple_name(part))
}

fn documentation_path_allowed(path: &str) -> bool {
    let components: Vec<_> = Path::new(path)
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect();
    if components.iter().any(|part| {
        matches!(
            *part,
            ".git"
                | ".hg"
                | ".nox"
                | ".tox"
                | ".venv"
                | "venv"
                | "__pycache__"
                | "_build"
                | "build"
                | "dist"
                | "node_modules"
                | "site-packages"
                | "test"
                | "tests"
                | "testing"
        )
    }) {
        return false;
    }
    let Some(file) = components.last() else {
        return false;
    };
    let file = file.to_ascii_lowercase();
    ![
        "changelog",
        "changes",
        "history",
        "news",
        "release",
        "whatsnew",
        "whats_new",
        "whats-new",
        "upgrading",
        "migration",
    ]
    .iter()
    .any(|prefix| file.starts_with(prefix))
}

#[derive(Default)]
struct AttributeDocumentation {
    documented: bool,
    private: bool,
}

fn attribute_documentation(
    source: &str,
    line: usize,
    following_docstring: Option<&str>,
) -> AttributeDocumentation {
    let lines: Vec<_> = source.lines().collect();
    let mut comments = Vec::new();
    let mut index = line.saturating_sub(2);
    if index < lines.len() && lines[index].trim_start().starts_with("#:") {
        while let Some(current) = lines.get(index) {
            let Some(comment) = current.trim_start().strip_prefix("#:") else {
                break;
            };
            comments.push(comment.trim());
            if index == 0 {
                break;
            }
            index -= 1;
        }
        comments.reverse();
    } else if let Some(current) = line.checked_sub(1).and_then(|line| lines.get(line))
        && let Some(comment) = trailing_doc_comment(current)
    {
        comments.push(comment.trim());
    }
    if comments.is_empty()
        && let Some(docstring) = following_docstring.filter(|doc| !doc.trim().is_empty())
    {
        comments.push(docstring.trim());
    }
    let documented = comments.iter().any(|comment| !comment.trim().is_empty());
    let private = comments
        .iter()
        .any(|comment| comment.contains(":meta private:") || comment.contains("@private"));
    AttributeDocumentation {
        documented,
        private,
    }
}

fn trailing_doc_comment(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == delimiter {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '#' if line[index..].starts_with("#:") => return line.get(index + 2..),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "invoked by the pinned Phase 0.3 engine conformance adapter"]
    fn pinned_public_api_engine_port() {
        let root = PathBuf::from(
            std::env::var_os("SKARMORY_PHASE03_PUBLIC_API_FIXTURE")
                .expect("the conformance adapter must provide the staged project"),
        );
        let output = PathBuf::from(
            std::env::var_os("SKARMORY_PHASE03_PUBLIC_API_REPORT")
                .expect("the conformance adapter must provide the report path"),
        );
        let discovery =
            crate::preview_source::discover(&root, &[], crate::preview_source::FileEntry::None);
        let mut analyzed = Vec::new();
        let mut extraction_issues = Vec::new();
        for file in &discovery.files {
            let source = std::fs::read_to_string(root.join(&file.label)).unwrap();
            let facts = match skarmory_python::phase02::extract_with_project_wildcards(&source) {
                Ok(facts) => facts,
                Err(error) => {
                    extraction_issues.push(serde_json::json!({
                        "path": file.label,
                        "kind": error.kind,
                        "message": error.message,
                        "line": error.location.line,
                        "column": error.location.column,
                    }));
                    continue;
                }
            };
            let module_name = file.name.strip_suffix(".__init__").unwrap_or(&file.name);
            analyzed.push(AnalyzedFile {
                path: file.label.clone(),
                module: module_name.to_owned(),
                is_package: file.label.ends_with("__init__.py"),
                fastapi_router_mode: FastapiRouterMode::Auto,
                facts,
            });
        }
        let extracted_paths: Vec<_> = analyzed.iter().map(|file| file.path.clone()).collect();
        let mut analysis = analyze_with_verification(
            &analyzed,
            &[],
            None,
            None,
            None,
            true,
            FrameworkInputs {
                discovery: Some(&discovery),
                ..FrameworkInputs::default()
            },
        );
        let mut unused = BTreeSet::new();
        let mut confidence = BTreeMap::new();
        for finding in &analysis.findings {
            unused.insert(finding.full_name.clone());
            confidence.insert(finding.full_name.clone(), finding.confidence);
        }
        let api_export_names = std::mem::take(&mut analysis.public_api_export_names);
        let analysis_issues = std::mem::take(&mut analysis.issues);
        let serialized_analysis_issues = serde_json::to_value(&analysis_issues).unwrap();
        let report = serde_json::json!({
            "selected_paths": discovery.files.iter().map(|file| file.label.clone()).collect::<Vec<_>>(),
            "extracted_paths": extracted_paths,
            "extracted_files": analyzed.len(),
            "extraction_issues": extraction_issues,
            "complete": discovery.issues.is_empty()
                && extraction_issues.is_empty()
                && analysis_issues.is_empty(),
            "api_targets": std::mem::take(&mut analysis.public_api_targets),
            "api_export_names": api_export_names,
            "unused": unused,
            "confidence": confidence,
            "issues": serialized_analysis_issues.clone(),
            "analysis_issues": serialized_analysis_issues,
            "uncertainties": analysis.uncertainties,
            "discovery_issues": discovery.issues,
        });
        std::fs::write(output, serde_json::to_vec(&report).unwrap()).unwrap();
    }

    fn analyze_public_api_fixture(project: &tempfile::TempDir, files: &[(&str, &str)]) -> Analysis {
        for (path, source) in files {
            let path = project.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, source).unwrap();
        }
        let discovery = crate::preview_source::discover(
            project.path(),
            &[],
            crate::preview_source::FileEntry::None,
        );
        assert!(discovery.issues.is_empty(), "{:?}", discovery.issues);
        let analyzed: Vec<_> = discovery
            .files
            .iter()
            .map(|file| {
                let source = std::fs::read_to_string(project.path().join(&file.label)).unwrap();
                let module_name = file.name.strip_suffix(".__init__").unwrap_or(&file.name);
                AnalyzedFile {
                    path: file.label.clone(),
                    module: module_name.to_owned(),
                    is_package: file.label.ends_with("__init__.py"),
                    fastapi_router_mode: FastapiRouterMode::Auto,
                    facts: skarmory_python::phase02::extract_with_project_wildcards(&source)
                        .unwrap(),
                }
            })
            .collect();
        analyze_with_verification(
            &analyzed,
            &[],
            None,
            None,
            None,
            true,
            FrameworkInputs {
                discovery: Some(&discovery),
                ..FrameworkInputs::default()
            },
        )
    }

    #[test]
    fn documentation_references_skip_code_and_respect_current_module() {
        let refs = documentation_references(
            ".. currentmodule:: lib.api\n\n.. autofunction:: run\n\n.. code-block:: python\n\n    :func:`hidden.example`\n\n:class:`lib.api.Client`\n",
        );
        assert_eq!(
            refs.objects,
            BTreeSet::from(["lib.api.Client".to_owned(), "lib.api.run".to_owned()])
        );
    }

    #[test]
    fn module_directives_require_an_explicit_members_option() {
        let refs = documentation_references(
            ".. automodule:: lib.api\n\n.. automodule:: lib.other\n   :members:\n   :exclude-members: hidden\n",
        );
        assert_eq!(
            refs.modules.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from(["lib.other".to_owned()])
        );
        assert!(refs.objects.is_empty());
    }

    #[test]
    fn eval_rst_automodule_preserves_undocumented_member_selection_and_source() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                ("lib/__init__.py", ""),
                (
                    "lib/api.py",
                    "def rendered():\n    return 1\ndef excluded():\n    return 2\ndef neighbor():\n    return 3\ndef _private():\n    return 4\n",
                ),
                ("lib/other.py", "def unrelated_neighbor():\n    return 5\n"),
                (
                    "docs/api.md",
                    "```{eval-rst}\n.. automodule:: lib.api\n    :members:\n    :undoc-members:\n    :exclude-members: excluded\n```\n",
                ),
            ],
        );

        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.full_name == "lib.api.rendered")
        );
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.full_name == "lib.api.neighbor")
        );
        for name in ["excluded", "_private"] {
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == format!("lib.api.{name}")),
                "{name} should remain a candidate"
            );
        }
        assert!(
            report
                .findings
                .iter()
                .any(|finding| { finding.full_name == "lib.other.unrelated_neighbor" })
        );
        let evidence = report
            .evidence
            .iter()
            .find(|evidence| {
                evidence.full_name == "lib.api.rendered" && evidence.kind == "api_docs_reference"
            })
            .unwrap();
        assert_eq!(evidence.documentation_sources, ["docs/api.md"]);
    }

    #[test]
    fn repeated_module_directives_preserve_each_member_selection() {
        let refs = documentation_references_for(
            "::: lib.api\n    options:\n      members: [first]\n\n::: lib.api\n    options:\n      members: [second]\n",
            true,
        );
        let selections = refs.modules.get("lib.api").unwrap();
        assert_eq!(selections.len(), 2);
        assert_eq!(
            selections[0].members.as_ref().unwrap(),
            &BTreeSet::from(["first".to_owned()])
        );
        assert_eq!(
            selections[1].members.as_ref().unwrap(),
            &BTreeSet::from(["second".to_owned()])
        );
    }

    #[test]
    fn rendered_class_only_retains_explicitly_documented_public_methods() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                ("lib/__init__.py", ""),
                (
                    "lib/api.py",
                    "class Client:\n    def selected(self):\n        return 1\n    def unrendered(self):\n        return 2\n    def internal(self):\n        \"\"\":meta private:\"\"\"\n        return 3\n\nAlias = Client\n",
                ),
                ("docs/client.rst", ".. autoclass:: lib.api.Alias\n"),
                (
                    "docs/methods.rst",
                    ".. automethod:: lib.api.Client.selected\n\n.. automethod:: lib.api.Client.internal\n",
                ),
            ],
        );
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        let evidence: BTreeMap<_, _> = report
            .evidence
            .iter()
            .filter(|evidence| evidence.kind == "api_docs_reference")
            .map(|evidence| {
                (
                    evidence.full_name.as_str(),
                    evidence.documentation_sources.as_slice(),
                )
            })
            .collect();
        assert_eq!(evidence.len(), 2);
        assert_eq!(evidence["lib.api.Client"], ["docs/client.rst"]);
        assert_eq!(evidence["lib.api.Client.selected"], ["docs/methods.rst"]);
        for name in ["internal", "unrendered"] {
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == format!("lib.api.Client.{name}"))
            );
        }
    }

    #[test]
    fn rendered_module_options_use_only_the_prefix_and_preserve_filter_order() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                ("lib/__init__.py", ""),
                (
                    "lib/rst.py",
                    "def documented():\n    \"\"\"Public.\"\"\"\n    return 1\ndef unrendered():\n    return 2\n",
                ),
                (
                    "lib/markdown.py",
                    "def unmatched():\n    \"\"\"Public.\"\"\"\n    return 1\ndef excluded():\n    \"\"\"Public.\"\"\"\n    return 2\ndef selected():\n    \"\"\"Public.\"\"\"\n    return 3\n",
                ),
                (
                    "docs/api.rst",
                    ".. automodule:: lib.rst\n   :members:\n\n   Directive body.\n\n   :undoc-members:\n   :exclude-members: documented\n",
                ),
                (
                    "docs/api.md",
                    "::: lib.markdown\n    options:\n      filters: [\"!excluded\", \"!selected\", \"^selected$\"]\n",
                ),
            ],
        );
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        let evidence: BTreeSet<_> = report
            .evidence
            .iter()
            .filter(|evidence| evidence.kind == "api_docs_reference")
            .map(|evidence| evidence.full_name.as_str())
            .collect();
        assert_eq!(
            evidence,
            BTreeSet::from([
                "lib.rst.documented",
                "lib.markdown.unmatched",
                "lib.markdown.selected"
            ])
        );
        for name in ["lib.rst.unrendered", "lib.markdown.excluded"] {
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == name)
            );
        }
    }

    #[test]
    fn repeated_documentation_selections_retain_the_union_of_members() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                ("lib/__init__.py", ""),
                (
                    "lib/api.py",
                    "def first():\n    return 1\ndef second():\n    return 2\ndef hidden():\n    return 3\n",
                ),
                (
                    "docs/api.md",
                    "::: lib.api\n    options:\n      members: [first]\n\n::: lib.api\n    options:\n      members: [second]\n",
                ),
            ],
        );
        for name in ["first", "second"] {
            assert!(
                !report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == format!("lib.api.{name}"))
            );
        }
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.full_name == "lib.api.hidden")
        );
    }

    #[test]
    fn myst_directives_roles_and_unique_relative_targets_are_collected() {
        let refs = documentation_references_for(
            "```{py:function} lib.api.visible\n\n```\n\n```{py:function} lib.api.private\n:meta private:\n```\n\nSee {py:func}`lib.api.visible` and {py:func}`.unique.public_control`.\n\n~~~python\n{py:func}`lib.api.hidden`\n~~~\n",
            true,
        );
        assert_eq!(refs.objects, BTreeSet::from(["lib.api.visible".to_owned()]));
        assert_eq!(
            refs.object_suffixes,
            BTreeSet::from(["unique.public_control".to_owned()])
        );
    }

    #[test]
    fn role_targets_handle_non_ascii_text_and_inline_code() {
        let refs = documentation_references(
            "Unicode: café; see :func:`lib.api.visible`. Example ``:func:`lib.api.hidden```\n",
        );
        assert_eq!(refs.objects, BTreeSet::from(["lib.api.visible".to_owned()]));
    }

    #[test]
    fn markdown_reference_parser_skips_literal_containers_and_link_attributes() {
        let refs = documentation_references_for(
            "<pre>\n{func}`lib.api.hidden`\n</pre>\n\n> ```text\n> {func}`lib.api.hidden`\n> ```\n\n[link](https://example.org \"{func}`lib.api.hidden`\")\n\\{func}`lib.api.hidden`\n\n> See {func}`lib.api.visible`.\n",
            true,
        );
        assert_eq!(refs.objects, BTreeSet::from(["lib.api.visible".to_owned()]));
    }

    #[test]
    fn role_targets_supports_inverse_rst_roles_without_reading_escaped_roles() {
        assert_eq!(
            role_targets(
                r"\:func:`hidden` and `lib.api.visible`:func: and {py:func}`lib.api.other`",
                false
            ),
            vec!["lib.api.visible", "lib.api.other"]
        );
    }

    #[test]
    fn attribute_documentation_preserves_privacy_and_byte_safe_offsets() {
        let doc = attribute_documentation("PUBLIC_VALUE = \"💚\"  #: Public metadata.\n", 1, None);
        assert!(doc.documented);
        assert!(!doc.private);
        let private = attribute_documentation(
            "#: :meta private:\n#: Additional description.\nPRIVATE_VALUE = 1\n",
            3,
            None,
        );
        assert!(private.documented);
        assert!(private.private);
        let empty = attribute_documentation("EMPTY_VALUE = 1\n\"\"\n", 1, Some(""));
        assert!(!empty.documented);
    }

    #[test]
    fn annotation_only_all_does_not_hide_documented_attributes() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                ("lib/__init__.py", ""),
                (
                    "lib/annotated.py",
                    "__all__: list[str]\nPUBLIC_URL = 'https://example.invalid/public'\n\"\"\"Public URL.\"\"\"\n",
                ),
                (
                    "lib/excluded.py",
                    "__all__ = []\nHIDDEN_URL = 'https://example.invalid/private'\n\"\"\"Private URL.\"\"\"\n",
                ),
            ],
        );
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| { finding.full_name == "lib.annotated.PUBLIC_URL" })
        );
        assert!(
            report
                .findings
                .iter()
                .any(|finding| { finding.full_name == "lib.excluded.HIDDEN_URL" })
        );
    }

    #[test]
    fn lazy_attach_exports_are_invalidated_by_later_export_list_mutation() {
        for mutation in ["__all__.clear()", "alias = __all__\nmutate(alias)"] {
            let project = tempfile::tempdir().unwrap();
            let report = analyze_public_api_fixture(
                &project,
                &[
                    (
                        "lib/__init__.py",
                        &format!(
                            "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach(__name__, submod_attrs={{'impl': ['candidate']}})\n{mutation}\n"
                        ),
                    ),
                    ("lib/impl.py", "def candidate(path):\n    return path\n"),
                ],
            );
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == "lib.impl.candidate"),
                "{mutation} unexpectedly retained the lazy target"
            );
        }
    }

    #[test]
    fn opaque_runtime_exports_keep_possible_targets_and_independent_findings() {
        for (source, label) in [
            (
                "def live():\n    return helper()\ndef helper():\n    return 1\ndef get_exports():\n    return ['live']\n__all__ = get_exports()\n",
                "computed export names",
            ),
            (
                "def live():\n    return helper()\ndef helper():\n    return 1\nexports = ['live']\n__all__ = exports\n",
                "an opaque list alias",
            ),
        ] {
            let project = tempfile::tempdir().unwrap();
            let report = analyze_public_api_fixture(
                &project,
                &[
                    ("app.py", source),
                    ("other.py", "def independent_dead():\n    return 2\n"),
                ],
            );
            assert!(
                report
                    .issues
                    .iter()
                    .any(|issue| issue.kind == "opaque_exports")
            );
            assert!(
                !report
                    .findings
                    .iter()
                    .any(|finding| matches!(finding.full_name.as_str(), "app.live" | "app.helper")),
                "{label} allowed a possible export or its callee to be reported dead"
            );
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == "other.independent_dead")
            );
        }
    }

    #[test]
    fn opaque_imported_exports_keep_only_names_from_a_stable_local_list() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                ("lib/__init__.py", ""),
                (
                    "lib/impl.py",
                    "from .exports import __all__\ndef visible():\n    return helper()\ndef helper():\n    return 1\nHIDDEN_URL = 'https://example.invalid/private'\n\"\"\"Documented but excluded.\"\"\"\n",
                ),
                ("lib/exports.py", "__all__ = ['visible']\n"),
            ],
        );
        assert!(
            report
                .issues
                .iter()
                .any(|issue| { issue.kind == "opaque_exports" && issue.path == "lib/impl.py" })
        );
        assert!(
            report.issues.iter().any(|issue| {
                issue.kind == "unresolved_export" && issue.path == "lib/exports.py"
            })
        );
        assert!(
            !report.findings.iter().any(|finding| {
                matches!(
                    finding.full_name.as_str(),
                    "lib.impl.visible" | "lib.impl.helper"
                )
            }),
            "a listed name and its callee must remain possible exports"
        );
        assert!(
            report
                .findings
                .iter()
                .any(|finding| { finding.full_name == "lib.impl.HIDDEN_URL" })
        );
    }

    #[test]
    fn append_export_exception_uses_the_original_list_order() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[(
                "app.py",
                "def live():\n    return 1\nname = 'live'\n__all__ = ['z_missing']\n__all__.append(name)\n",
            )],
        );
        assert!(report.issues.iter().any(|issue| {
            issue.kind == "unresolved_export"
                && issue.message == "public export z_missing could not be resolved"
        }));
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.full_name == "app.live")
        );
    }

    #[test]
    fn proven_lazy_attach_resolves_only_its_static_targets() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                (
                    "lib/__init__.py",
                    "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach(__name__, submod_attrs={'impl': ['candidate']})\n",
                ),
                ("lib/impl.py", "def candidate(path):\n    return path\n"),
                ("lib/other.py", "def unrelated(path):\n    return path\n"),
            ],
        );
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.full_name == "lib.impl.candidate")
        );
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.full_name == "lib.other.unrelated")
        );
        assert!(
            !report
                .issues
                .iter()
                .any(|issue| issue.kind == "unresolved_unpack" || issue.kind == "opaque_exports"),
            "a proven lazy attachment must resolve its generated __all__ coverage"
        );
        assert!(report.issues.is_empty(), "{:?}", report.issues);
    }

    #[test]
    fn generated_lazy_exports_report_missing_targets_as_incomplete() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                (
                    "lib/__init__.py",
                    "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach(__name__, submod_attrs={'impl': ['candidate']})\n",
                ),
                ("lib/impl.py", "def unrelated():\n    return 1\n"),
            ],
        );
        assert!(report.issues.iter().any(|issue| {
            issue.kind == "unresolved_export"
                && issue.message == "public export candidate could not be resolved"
        }));
    }

    #[test]
    fn explicit_export_list_filters_lazy_attach_members() {
        for (all, should_retain) in [("[]", false), ("['candidate']", true)] {
            let project = tempfile::tempdir().unwrap();
            let report = analyze_public_api_fixture(
                &project,
                &[
                    (
                        "lib/__init__.py",
                        &format!(
                            "import lazy_loader as lazy\n__all__ = {all}\n__getattr__, __dir__, lazy_names = lazy.attach(__name__, submod_attrs={{'impl': ['candidate']}})\n"
                        ),
                    ),
                    ("lib/impl.py", "def candidate(path):\n    return path\n"),
                ],
            );
            assert_eq!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == "lib.impl.candidate"),
                !should_retain,
                "all={all}"
            );
        }
    }

    #[test]
    fn lazy_attachment_uses_the_last_attribute_owner() {
        for (metadata, first_expected, second_expected, incomplete) in [
            (
                "{'first': ['candidate'], 'second': ['candidate']}",
                true,
                false,
                false,
            ),
            (
                "{'first': ['candidate'], 'missing': ['candidate']}",
                true,
                true,
                true,
            ),
        ] {
            let project = tempfile::tempdir().unwrap();
            let report = analyze_public_api_fixture(
                &project,
                &[
                    (
                        "lib/__init__.py",
                        &format!(
                            "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach(__name__, submod_attrs={metadata})\n"
                        ),
                    ),
                    ("lib/first.py", "def candidate():\n    return 1\n"),
                    ("lib/second.py", "def candidate():\n    return 2\n"),
                ],
            );
            assert_eq!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == "lib.first.candidate"),
                first_expected,
                "metadata={metadata}"
            );
            assert_eq!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.full_name == "lib.second.candidate"),
                second_expected,
                "metadata={metadata}"
            );
            assert_eq!(
                report
                    .issues
                    .iter()
                    .any(|issue| issue.kind == "unresolved_export"),
                incomplete,
                "metadata={metadata}"
            );
        }
    }

    #[test]
    fn lazy_attach_stub_follows_only_current_relative_runtime_reexports() {
        for (runtime, stub, candidate_public) in [
            (
                "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach_stub(__name__, __file__)\n",
                "from .impl import candidate\n",
                true,
            ),
            (
                "import lazy_loader as lazy\nfrom .real import candidate\n__getattr__, __dir__, __all__ = lazy.attach_stub(__name__, __file__)\n",
                "from .impl import candidate\n",
                false,
            ),
            (
                "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach_stub(__name__, __file__)\n",
                "from .impl import candidate\nfrom .impl import other as renamed\n",
                false,
            ),
        ] {
            let project = tempfile::tempdir().unwrap();
            let report = analyze_public_api_fixture(
                &project,
                &[
                    ("lib/__init__.py", runtime),
                    (
                        "lib/impl.py",
                        "def candidate(path):\n    return path\ndef other(path):\n    return path\n",
                    ),
                    ("lib/real.py", "def candidate(path):\n    return path\n"),
                    ("lib/__init__.pyi", stub),
                ],
            );
            let candidate_found = report
                .findings
                .iter()
                .any(|finding| finding.full_name == "lib.impl.candidate");
            assert_eq!(
                candidate_found, !candidate_public,
                "runtime={runtime:?} stub={stub:?}"
            );
        }
    }

    #[test]
    fn generated_attach_stub_exports_have_complete_coverage_when_resolved() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                (
                    "lib/__init__.py",
                    "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach_stub(__name__, __file__)\n",
                ),
                ("lib/impl.py", "def candidate(path):\n    return path\n"),
                ("lib/__init__.pyi", "from .impl import candidate\n"),
            ],
        );
        assert!(!report.issues.iter().any(|issue| {
            issue.kind == "opaque_exports"
                && issue.path == "lib/__init__.py"
                && issue.message == "runtime __all__ may be mutated or escape bounded analysis"
        }));
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.full_name == "lib.impl.candidate")
        );
    }

    #[test]
    fn generated_attach_stub_reports_missing_targets_as_incomplete() {
        let project = tempfile::tempdir().unwrap();
        let report = analyze_public_api_fixture(
            &project,
            &[
                (
                    "lib/__init__.py",
                    "import lazy_loader as lazy\n__getattr__, __dir__, __all__ = lazy.attach_stub(__name__, __file__)\n",
                ),
                ("lib/impl.py", "def unrelated():\n    return 1\n"),
                ("lib/__init__.pyi", "from .impl import candidate\n"),
            ],
        );
        assert!(report.issues.iter().any(|issue| {
            issue.kind == "unresolved_export"
                && issue.message == "public export candidate could not be resolved"
        }));
    }
}
