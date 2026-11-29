//! Faithful Rust port of GNU make 4.4.1.
//!
//! This stub handles `--help` and `--version` only. Later commits fill in
//! option parsing and the rest of the tool.

use std::collections::BTreeMap;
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
#[derive(Clone)]
struct Var {
    /// `:=` and `::=` are expanded once, when the line is read.
    immediate: bool,
    value: String,
}

struct Database {
    default_goal: Option<String>,
    oneshell: bool,
    shell: Option<String>,
    shellflags: Option<String>,
    vars: BTreeMap<String, Var>,
    /// Text written by `$(info ...)`, including the trailing newline.
    info: String,
}

fn default_goal(db: &Database) -> Option<&str> {
    db.default_goal.as_deref()
}

fn apply_makefile(text: &str) -> Database {
    let mut db = Database {
        default_goal: None,
        oneshell: false,
        shell: None,
        shellflags: None,
        vars: BTreeMap::new(),
        info: String::new(),
    };
    let mut in_define = false;
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        let trimmed = line.trim();
        if in_define {
            if trimmed == "endef" {
                in_define = false;
            }
            continue;
        }
        if trimmed.starts_with("define ") {
            in_define = true;
            continue;
        }
        if let Some(names) = undefine_names(line) {
            for name in names {
                if name == ".DEFAULT_GOAL" {
                    db.default_goal = None;
                }
            }
            continue;
        }
        if let Some((name, immediate, value)) = assignment(line) {
            let stored = if immediate {
                let mut stack = Vec::new();
                expand(&value, &db.vars, &mut db.info, &mut stack)
            } else {
                value
            };
            if name == "SHELL" {
                db.shell = Some(stored.clone());
            } else if name == ".SHELLFLAGS" {
                db.shellflags = Some(stored.clone());
            }
            db.vars.insert(
                name,
                Var {
                    immediate,
                    value: stored,
                },
            );
            continue;
        }
        if trimmed.starts_with("$(") || trimmed.starts_with("${") {
            let mut stack = Vec::new();
            let _ = expand(trimmed, &db.vars, &mut db.info, &mut stack);
            continue;
        }
        if let Some(target) = rule_target(line) {
            if target == ".ONESHELL" {
                db.oneshell = true;
            } else if db.default_goal.is_none()
                && (!target.starts_with('.') || target.contains('/'))
            {
                db.default_goal = Some(target);
            }
        }
    }
    db
}

/// Split a shell word list into owned argv entries.
///
/// Quotes and backslashes are handled here. The result grows as a `Vec`,
/// so a short `.SHELLFLAGS` value cannot walk off a fixed C buffer
/// (Savannah #67777 / #65588).
fn split_shell_words(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' {
            in_word = true;
            i += 1;
            if i < chars.len() {
                cur.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_word = true;
            let quote = ch;
            i += 1;
            while i < chars.len() && chars[i] != quote {
                if quote == '"' && chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                }
                cur.push(chars[i]);
                i += 1;
            }
            if i < chars.len() && chars[i] == quote {
                i += 1;
            }
            continue;
        }
        if ch.is_whitespace() {
            if in_word {
                words.push(std::mem::take(&mut cur));
                in_word = false;
            }
            i += 1;
            continue;
        }
        in_word = true;
        cur.push(ch);
        i += 1;
    }
    if in_word {
        words.push(cur);
    }
    words
}

fn command_argv(shell: &str, shellflags: &str, line: &str) -> Vec<String> {
    let mut argv = Vec::new();
    argv.push(shell.to_string());
    argv.extend(split_shell_words(shellflags));
    argv.push(line.to_string());
    argv
}

fn assignment(line: &str) -> Option<(String, bool, String)> {
    if line.starts_with('\t') {
        return None;
    }
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let eq = trimmed.find('=')?;
    let bytes = trimmed.as_bytes();
    let mut op_start = eq;
    if op_start > 0 && matches!(bytes[op_start - 1], b':' | b'+' | b'?' | b'!') {
        op_start -= 1;
        if bytes[op_start] == b':' && op_start > 0 && bytes[op_start - 1] == b':' {
            op_start -= 1;
        }
    }
    let name = trimmed[..op_start].trim();
    if name.is_empty() || name.split_whitespace().nth(1).is_some() {
        return None;
    }
    // Keep trailing spaces. GNU make keeps them, and a later `let` bug
    // depends on that. Drop only the padding just after the operator.
    let value = trimmed[eq + 1..].trim_start();
    let immediate = trimmed[op_start..eq].contains(':');
    Some((name.to_string(), immediate, value.to_string()))
}

/// Whitespace-separated words. A run of two or more trailing blanks is one
/// empty word. GNU make's `let` walks that empty word through a NULL pointer
/// and segfaults (Savannah #67701). The empty word is an empty string here.
fn let_words(list: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = list;
    while let Some(start) = rest.find(|c: char| !c.is_whitespace()) {
        rest = &rest[start..];
        let end = rest
            .find(char::is_whitespace)
            .unwrap_or(rest.len());
        words.push(rest[..end].to_string());
        rest = &rest[end..];
    }
    let trailing = list.chars().rev().take_while(|c| c.is_whitespace()).count();
    if trailing >= 2 {
        words.push(String::new());
    }
    words
}

fn let_bindings(names: &[String], list: &str) -> Vec<(String, String)> {
    let words = let_words(list);
    let mut bound = Vec::new();
    let mut idx = 0;
    for (n, name) in names.iter().enumerate() {
        if n + 1 == names.len() {
            let rest = if idx >= words.len() {
                String::new()
            } else {
                words[idx..].join(" ")
            };
            bound.push((name.clone(), rest));
        } else if idx < words.len() {
            bound.push((name.clone(), words[idx].clone()));
            idx += 1;
        } else {
            bound.push((name.clone(), String::new()));
        }
    }
    bound
}

fn make_words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

fn expand(text: &str, vars: &BTreeMap<String, Var>, info: &mut String, stack: &mut Vec<String>) -> String {
    if stack.len() > 32 {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' || i + 1 >= chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if chars[i + 1] == '$' {
            out.push('$');
            i += 2;
            continue;
        }
        if chars[i + 1] == '(' || chars[i + 1] == '{' {
            let open = chars[i + 1];
            let close = if open == '(' { ')' } else { '}' };
            i += 2;
            let start = i;
            let mut depth = 1;
            while i < chars.len() && depth > 0 {
                if chars[i] == open {
                    depth += 1;
                } else if chars[i] == close {
                    depth -= 1;
                }
                if depth > 0 {
                    i += 1;
                }
            }
            let inner: String = chars[start..i].iter().collect();
            if i < chars.len() && chars[i] == close {
                i += 1;
            }
            out.push_str(&expand_ref(&inner, vars, info, stack));
            continue;
        }
        let name = chars[i + 1].to_string();
        out.push_str(&lookup(&name, vars, info, stack));
        i += 2;
    }
    out
}

fn expand_ref(inner: &str, vars: &BTreeMap<String, Var>, info: &mut String, stack: &mut Vec<String>) -> String {
    if let Some((name, args)) = function_call(inner) {
        return match name.as_str() {
            "let" => eval_let(&args, vars, info, stack),
            "call" => eval_call(&args, vars, info, stack),
            "info" => {
                let text = expand(args.first().map(String::as_str).unwrap_or(""), vars, info, stack);
                info.push_str(&text);
                info.push('\n');
                String::new()
            }
            _ => lookup(&name, vars, info, stack),
        };
    }
    lookup(inner.trim(), vars, info, stack)
}

fn lookup(name: &str, vars: &BTreeMap<String, Var>, info: &mut String, stack: &mut Vec<String>) -> String {
    if stack.iter().any(|seen| seen == name) {
        return String::new();
    }
    let Some(var) = vars.get(name) else {
        return String::new();
    };
    if var.immediate {
        return var.value.clone();
    }
    stack.push(name.to_string());
    let value = expand(&var.value, vars, info, stack);
    stack.pop();
    value
}

fn function_call(inner: &str) -> Option<(String, Vec<String>)> {
    let mut name = String::new();
    let mut chars = inner.chars();
    for ch in chars.by_ref() {
        if ch.is_whitespace() || ch == ',' {
            break;
        }
        name.push(ch);
    }
    if !matches!(name.as_str(), "let" | "call" | "info") {
        return None;
    }
    let rest: String = chars.collect();
    let rest = rest.strip_prefix(' ').unwrap_or(&rest);
    if name == "info" {
        return Some((name, vec![rest.to_string()]));
    }
    Some((name, split_args(rest)))
}

fn split_args(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && (chars[i + 1] == '(' || chars[i + 1] == '{') {
            let open = chars[i + 1];
            let close = if open == '(' { ')' } else { '}' };
            cur.push('$');
            cur.push(open);
            i += 2;
            let mut depth = 1;
            while i < chars.len() && depth > 0 {
                if chars[i] == open {
                    depth += 1;
                } else if chars[i] == close {
                    depth -= 1;
                }
                if depth > 0 {
                    cur.push(chars[i]);
                }
                i += 1;
            }
            if depth == 0 {
                cur.push(close);
            }
            continue;
        }
        if chars[i] == ',' {
            args.push(std::mem::take(&mut cur));
            i += 1;
            continue;
        }
        cur.push(chars[i]);
        i += 1;
    }
    args.push(cur);
    args
}

fn eval_let(args: &[String], vars: &BTreeMap<String, Var>, info: &mut String, stack: &mut Vec<String>) -> String {
    let names_text = expand(args.first().map(String::as_str).unwrap_or(""), vars, info, stack);
    let list_text = expand(args.get(1).map(String::as_str).unwrap_or(""), vars, info, stack);
    let body = args.get(2).cloned().unwrap_or_default();
    let names = make_words(&names_text);
    let mut local = vars.clone();
    for (name, value) in let_bindings(&names, &list_text) {
        local.insert(name, Var { immediate: true, value });
    }
    let mut nested = stack.clone();
    expand(&body, &local, info, &mut nested)
}

fn eval_call(args: &[String], vars: &BTreeMap<String, Var>, info: &mut String, stack: &mut Vec<String>) -> String {
    let fname = expand(args.first().map(String::as_str).unwrap_or(""), vars, info, stack);
    let body = vars.get(fname.trim()).map(|var| var.value.clone()).unwrap_or_default();
    let mut local = vars.clone();
    for (i, arg) in args.iter().skip(1).enumerate() {
        let value = expand(arg, vars, info, stack);
        local.insert(
            (i + 1).to_string(),
            Var {
                immediate: true,
                value,
            },
        );
    }
    let mut nested = stack.clone();
    expand(&body, &local, info, &mut nested)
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
    if !db.info.is_empty() {
        print!("{}", db.info);
    }
    // Build the shell argv even when recipe execution is not implemented.
    // A quoted `.SHELLFLAGS` must not crash (Savannah #67777).
    if let (Some(shell), Some(flags)) = (db.shell.as_deref(), db.shellflags.as_deref())
        && command_argv(shell, flags, "").is_empty()
    {
        return 2;
    }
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

    #[test]
    fn shellflags_quotes_stay_inside_owned_argv() {
        let flags = r#"-c "$@" - /bin/bash -c"#;
        let argv = command_argv("./pargs", flags, "this is a test text");
        assert_eq!(
            argv,
            vec![
                "./pargs",
                "-c",
                "$@",
                "-",
                "/bin/bash",
                "-c",
                "this is a test text",
            ]
        );
    }

    #[test]
    fn oneshell_quoted_shellflags_makefile_does_not_panic() {
        let text = ".ONESHELL:\nSHELL = echo\n.SHELLFLAGS = \"hello\"\nall:\n\tworld\n";
        let db = apply_makefile(text);
        assert!(db.oneshell);
        assert_eq!(default_goal(&db), Some("all"));
        let argv = command_argv(
            db.shell.as_deref().unwrap(),
            db.shellflags.as_deref().unwrap(),
            "world",
        );
        assert_eq!(argv, vec!["echo", "hello", "world"]);
    }

    #[test]
    fn let_two_trailing_spaces_are_an_empty_binding() {
        let list = "m_greetings.cpp  ";
        assert_eq!(list.len(), "m_greetings.cpp".len() + 2);
        let names = make_words("src mod rest");
        let bound = let_bindings(&names, list);
        assert_eq!(bound[0], ("src".to_string(), "m_greetings.cpp".to_string()));
        assert_eq!(bound[1].1, "");
        assert_eq!(bound[2].1, "");
        assert_eq!(let_words("m_greetings.cpp ").len(), 1);
    }

    #[test]
    fn let_makefile_with_trailing_spaces_does_not_panic() {
        let text = "\
PAIR_LIST = m_greetings.cpp  \n\
check_pair = $(let src mod rest,$1, )\n\
checked_list ::= $(call check_pair,$(PAIR_LIST))\n\
$(info $(checked_list))\n";
        assert!(text.lines().next().unwrap().ends_with("  "));
        let db = apply_makefile(text);
        assert_eq!(db.info, " \n");
        assert!(default_goal(&db).is_none());
    }

    #[test]
    fn many_quoted_shellflags_do_not_overflow() {
        let flags: String = (0..64).map(|n| format!("\"w{n}\"")).collect::<Vec<_>>().join(" ");
        let argv = command_argv("/bin/sh", &flags, "line");
        assert_eq!(argv.len(), 66);
        assert_eq!(argv[1], "w0");
        assert_eq!(argv[64], "w63");
        assert_eq!(argv[65], "line");
    }
}
