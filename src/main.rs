//! Faithful Rust port of GNU make 4.4.1.
//!
//! This stub handles `--help` and `--version` only. Later commits fill in
//! option parsing and the rest of the tool.

use std::fs;
use std::path::Path;

fn program_name() -> String {
    std::env::args()
        .next()
        .unwrap_or_else(|| "make".to_string())
}

fn version_text() -> &'static str {
    include_str!("version.txt")
}

fn help_text() -> &'static str {
    include_str!("help.txt")
}

/// The default goal is an owned name. `None` means there is no goal.
/// Undefining `.DEFAULT_GOAL` stores `None`. A later lookup sees "no goal"
/// and never a dangling pointer (Savannah #68769, GNU make 4.4.1 segfault).
struct Database {
    default_goal: Option<String>,
}

fn default_goal(db: &Database) -> Option<&str> {
    db.default_goal.as_deref()
}

fn apply_makefile(text: &str) -> Database {
    let mut db = Database {
        default_goal: None,
    };
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if let Some(names) = undefine_names(line) {
            for name in names {
                if name == ".DEFAULT_GOAL" {
                    db.default_goal = None;
                }
            }
            continue;
        }
        if let Some(target) = rule_target(line)
            && db.default_goal.is_none()
        {
            db.default_goal = Some(target);
        }
    }
    db
}

fn undefine_names(line: &str) -> Option<Vec<String>> {
    let rest = line.trim().strip_prefix("undefine ")?;
    let rest = rest.split('#').next().unwrap_or(rest).trim();
    if rest.is_empty() {
        return None;
    }
    Some(rest.split_whitespace().map(str::to_string).collect())
}

fn rule_target(line: &str) -> Option<String> {
    if line.starts_with('\t') {
        return None;
    }
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (lhs, _) = trimmed.split_once(':')?;
    if lhs.contains('=') {
        return None;
    }
    let name = lhs.split_whitespace().next()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn read_default_makefile() -> Option<String> {
    for name in ["GNUmakefile", "makefile", "Makefile"] {
        let path = Path::new(name);
        if path.is_file()
            && let Ok(text) = fs::read_to_string(path)
        {
            return Some(text);
        }
    }
    None
}

fn no_targets_message(program: &str) -> String {
    format!("{program}: *** No targets.  Stop.\n")
}

fn main() {
    let code = dispatch();
    if code != 0 {
        std::process::exit(code);
    }
}

fn dispatch() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let prog = program_name();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("make");
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", help_text());
        return 0;
    }
    if args.iter().any(|a| a == "--version" || a == "-v") {
        print!("{}", version_text());
        return 0;
    }
    if args.len() > 1 {
        eprintln!("{name}: Try '{name} --help' for more information.");
        return 2;
    }
    let Some(text) = read_default_makefile() else {
        return 2;
    };
    let db = apply_makefile(&text);
    if default_goal(&db).is_none() {
        eprint!("{}", no_targets_message(name));
    }
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_make_4_4_1() {
        let text = version_text();
        assert!(text.contains("GNU Make 4.4.1"));
        assert!(text.contains("License GPLv3+"));
    }

    #[test]
    fn help_lists_expected_flags_and_bug_address() {
        let body = help_text();
        assert!(body.contains("--just-print"));
        assert!(body.contains("bug-make@gnu.org"));
    }

    #[test]
    fn undefine_default_goal_leaves_no_goal() {
        let db = apply_makefile("undefine .DEFAULT_GOAL\n");
        assert!(default_goal(&db).is_none());
        assert_eq!(
            no_targets_message("make"),
            "make: *** No targets.  Stop.\n"
        );
    }

    #[test]
    fn undefine_clears_an_earlier_goal() {
        let db = apply_makefile("all:\n\ttrue\nundefine .DEFAULT_GOAL\n");
        assert!(default_goal(&db).is_none());
    }

    #[test]
    fn target_after_undefine_is_a_new_owned_goal() {
        let db = apply_makefile("undefine .DEFAULT_GOAL\nall:\n\ttrue\n");
        assert_eq!(default_goal(&db), Some("all"));
    }
}
