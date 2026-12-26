use regex::Regex;
use std::io;
use std::path::Path;

pub struct Rule {
    exclude: bool,
    directories_only: bool,
    pattern: Regex,
}

pub fn parse(text: &str) -> io::Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported rsync rule on line {}", index + 1),
            )
        };
        let (action, pattern) = line.split_once(' ').ok_or_else(invalid)?;
        let directories_only = pattern.ends_with('/');
        let pattern = pattern.strip_suffix('/').unwrap_or(pattern);
        let (anchor, pattern) = match pattern.strip_prefix('/') {
            Some(rest) => ("^", rest),
            None => ("(?:^|/)", pattern),
        };
        if !matches!(action, "+" | "-")
            || pattern.is_empty()
            || pattern.contains("**")
            || pattern.contains(['[', '\\'])
        {
            return Err(invalid());
        }
        let glob = regex::escape(pattern)
            .replace(r"\*", "[^/]*")
            .replace(r"\?", "[^/]");
        rules.push(Rule {
            exclude: action == "-",
            directories_only,
            pattern: Regex::new(&format!("{anchor}{glob}$")).map_err(|_| invalid())?,
        });
    }
    Ok(rules)
}

pub fn excluded(rules: &[Rule], path: &Path, parent_depth: usize, is_dir: bool) -> bool {
    let root = path.ancestors().nth(parent_depth + 1).unwrap();
    let relative = path.strip_prefix(root).unwrap().to_string_lossy();
    #[cfg(windows)]
    let relative = relative.replace('\\', "/");
    rules
        .iter()
        .find(|rule| (!rule.directories_only || is_dir) && rule.pattern.is_match(&relative))
        .is_some_and(|rule| rule.exclude)
}
