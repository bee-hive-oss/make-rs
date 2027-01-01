//! Faithful Rust port of GNU make 4.4.1.
//!
//! This stub handles `--help` and `--version` only. Later commits fill in
//! option parsing and the rest of the tool.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn program_name() -> String {
    std::env::args_os().next().map_or_else(
        || "make".to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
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
    /// Makefile line of the definition, for error messages.
    line: usize,
}

/// Deepest nesting of references that is expanded. GNU make has no such limit
/// for `$(call ...)` and crashes when a function calls itself forever.
const MAX_DEPTH: usize = 600;

/// Functions of GNU make that are not supported yet. Read as a variable, their
/// name would expand to nothing without a word.
const UNSUPPORTED_FUNCTIONS: [&str; 36] = [
    "abspath", "addprefix", "addsuffix", "and", "basename", "dir", "error", "eval", "file",
    "filter", "filter-out", "findstring", "firstword", "flavor", "foreach", "guile", "if",
    "intcmp", "join", "lastword", "notdir", "or", "origin", "patsubst", "realpath", "shell",
    "sort", "strip", "subst", "suffix", "value", "warning", "wildcard", "word", "wordlist",
    "words",
];

/// Variables that GNU make defines itself. Read as undefined ones, they would
/// expand to nothing without a word.
const BUILT_IN_VARIABLES: &str = "\
    .DEFAULT_GOAL .FEATURES .INCLUDE_DIRS .LIBPATTERNS .SHELLFLAGS .VARIABLES AR ARFLAGS AS CC \
    CHECKOUT,v CO COMPILE.C COMPILE.F COMPILE.S COMPILE.c COMPILE.cc COMPILE.cpp COMPILE.def \
    COMPILE.f COMPILE.m COMPILE.mod COMPILE.p COMPILE.r COMPILE.s CPP CTANGLE CURDIR CWEAVE CXX \
    F77 F77FLAGS FC GET LD LEX LEX.l LEX.m LINK.C LINK.F LINK.S LINK.c LINK.cc LINK.cpp LINK.f \
    LINK.m LINK.o LINK.p LINK.r LINK.s LINT LINT.c M2C MAKE MAKEFILE_LIST MAKEINFO MAKELEVEL \
    MAKE_COMMAND MAKE_HOST MAKE_VERSION OBJC OUTPUT_OPTION PC PREPROCESS.F PREPROCESS.S \
    PREPROCESS.r RM SHELL SUFFIXES TANGLE TEX TEXI2DVI WEAVE YACC YACC.m YACC.y MAKE_TERMERR \
    MAKE_TERMOUT";

/// Directives that are not supported yet and change what other lines mean.
const UNSUPPORTED_DIRECTIVES: [&str; 13] = [
    "define", "ifeq", "ifneq", "ifdef", "ifndef", "else", "endif", "include", "-include",
    "sinclude", "load", "-load", "override",
];

/// What expanding text does besides returning a value.
#[derive(Default)]
struct Effects {
    info: String,
    /// The first fatal error as `LINE: *** MESSAGE.  Stop.`. Nothing is expanded after it.
    error: Option<String>,
    /// Makefile line being read.
    line: usize,
    depth: usize,
}

impl Effects {
    fn unsupported(&mut self, what: &str) {
        self.error = Some(format!("{}: *** {what} is not supported yet.  Stop.", self.line));
    }

    fn unterminated(&mut self, inner: &str, close: char) {
        let what = match function_call(inner, if close == ')' { '(' } else { '{' }) {
            Some((name, _)) => format!("call to function '{name}': missing '{close}'"),
            None => "variable reference".to_string(),
        };
        self.error = Some(format!("{}: *** unterminated {what}.  Stop.", self.line));
    }
}

struct Database {
    default_goal: Option<String>,
    oneshell: bool,
    shell: Option<String>,
    shellflags: Option<String>,
    vars: BTreeMap<String, Var>,
    /// Text written by `$(info ...)`, including the trailing newline.
    info: String,
    /// Fatal error that stopped reading, see `Effects::error`.
    error: Option<String>,
}

fn default_goal(db: &Database) -> Option<&str> {
    db.default_goal.as_deref()
}

/// The environment as variables. GNU make sets the names left out here itself.
fn environment() -> BTreeMap<String, Var> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| {
            !["SHELL", "CURDIR", "MAKEFILE_LIST", "MAKEFLAGS", "MAKELEVEL"].contains(&name.as_str())
        })
        .map(|(name, value)| {
            (
                name,
                Var {
                    immediate: false,
                    value,
                    line: 0,
                },
            )
        })
        .collect()
}

/// Read a makefile. `vars` are the variables that exist before.
fn read_makefile(text: &str, vars: BTreeMap<String, Var>) -> Database {
    let mut db = Database {
        default_goal: None,
        oneshell: false,
        shell: None,
        shellflags: None,
        vars,
        info: String::new(),
        error: None,
    };
    let mut effects = Effects::default();
    let mut in_recipe = false;
    let mut after_rule = false;
    // Editors on Windows put a byte order mark in front of the first line.
    for line in text.trim_start_matches('\u{feff}').split('\n') {
        if effects.error.is_some() {
            break;
        }
        effects.line += 1;
        let tab = line.starts_with('\t');
        // Recipes are not run yet, so a line that continues one is only skipped.
        if in_recipe || (tab && after_rule) {
            in_recipe = is_continued(line);
            continue;
        }
        let line = line.trim_start_matches('\t');
        if let Some(what) = unsupported_line(line) {
            effects.unsupported(&what);
            break;
        }
        let line = line.trim_end_matches('\r');
        let line = strip_comment(line);
        let line = line.as_str();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        after_rule = false;
        if let Some(name) = undefined_name(line) {
            let name = expand_name(name, &db.vars, &mut effects);
            if name == ".DEFAULT_GOAL" {
                db.default_goal = None;
            }
            db.vars.remove(&name);
            continue;
        }
        if let Some((name, immediate, stored)) = assignment(line, &db.vars, &mut effects) {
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
                    line: effects.line,
                },
            );
            continue;
        }
        if effects.error.is_some() {
            break;
        }
        if matches!(
            trimmed.split_whitespace().next(),
            Some("export" | "unexport" | "vpath")
        ) {
            if let Some(names) = trimmed
                .strip_prefix("un")
                .unwrap_or(trimmed)
                .strip_prefix("export")
            {
                // GNU make creates the variables, so a later `?=` does not set them.
                let names = expand(names, &db.vars, &mut effects, &mut Vec::new());
                for name in names.split_whitespace() {
                    if !db.vars.contains_key(name) && !is_built_in(name, &db.vars) {
                        db.vars.insert(
                            name.to_string(),
                            Var {
                                immediate: false,
                                value: String::new(),
                                line: effects.line,
                            },
                        );
                    }
                }
            }
            continue;
        }
        if tab {
            effects.error = Some(format!(
                "{}: *** recipe commences before first target.  Stop.",
                effects.line
            ));
            break;
        }
        // shortcut: only a line that starts with a reference is expanded. The other
        // rules matter for their first target alone, as long as none is run.
        let expanded;
        let line = if trimmed.starts_with("$(") || trimmed.starts_with("${") {
            expanded = expand(trimmed, &db.vars, &mut effects, &mut Vec::new());
            if expanded.trim().is_empty() || effects.error.is_some() {
                continue;
            }
            expanded.as_str()
        } else {
            line
        };
        // `A B := 1` is a rule for A and B that sets a variable without a name.
        let unnamed =
            |(_, rest): (&str, &str)| rest.trim_start_matches([':', ' ']).starts_with('=');
        if line.split_once(':').is_some_and(unnamed) {
            effects.error = Some(format!("{}: *** empty variable name.  Stop.", effects.line));
            break;
        }
        if let Some(target) = rule_target(line) {
            // `all: A=1` sets a variable, a line with a tab after it is no recipe.
            after_rule = !line
                .split(';')
                .next()
                .is_some_and(|rule| rule.contains('='));
            if target == ".ONESHELL" {
                db.oneshell = true;
            } else if db.default_goal.is_none()
                && (!target.starts_with('.') || target.contains('/'))
            {
                db.default_goal = Some(target);
            }
        } else if !line.contains(':') {
            effects.error = Some(format!("{}: *** missing separator.  Stop.", effects.line));
        }
    }
    db.info = effects.info;
    db.error = effects.error;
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

/// Drop a comment. `\#` is a plain `#`, and one inside `$(...)` starts no comment.
fn strip_comment(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '#' => break,
            '\\' => {
                let run = chars[i..].iter().take_while(|c| **c == '\\').count();
                i += run;
                if chars.get(i) != Some(&'#') {
                    out.extend(std::iter::repeat_n('\\', run));
                    continue;
                }
                // Before a `#`, two backslashes stand for one.
                out.extend(std::iter::repeat_n('\\', run / 2));
                if run % 2 == 0 {
                    break;
                }
                out.push('#');
                i += 1;
            }
            '$' => {
                let start = i;
                i += 2;
                let close = match chars.get(start + 1) {
                    Some('(') => ')',
                    Some('{') => '}',
                    _ => '\0',
                };
                let mut depth = usize::from(close != '\0');
                while i < chars.len() && depth > 0 {
                    if chars[i] == chars[start + 1] {
                        depth += 1;
                    } else if chars[i] == close {
                        depth -= 1;
                    }
                    i += 1;
                }
                out.extend(&chars[start..i.min(chars.len())]);
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Name, whether the value is already expanded, and the value of an assignment.
/// `+=` and `?=` are resolved against the variables defined so far.
fn assignment(
    line: &str,
    vars: &BTreeMap<String, Var>,
    effects: &mut Effects,
) -> Option<(String, bool, String)> {
    let trimmed = line.trim_start();
    let eq = trimmed.find('=')?;
    let bytes = trimmed.as_bytes();
    let mut op_start = eq;
    if op_start > 0 && matches!(bytes[op_start - 1], b':' | b'+' | b'?' | b'!') {
        op_start -= 1;
        while bytes[op_start] == b':' && op_start > 0 && bytes[op_start - 1] == b':' {
            op_start -= 1;
        }
    }
    let name = trimmed[..op_start].trim();
    // With a colon in the name it is a rule: `all:A=1` sets A for one target.
    if name.is_empty() || name.contains(':') || name.split_whitespace().nth(1).is_some() {
        return None;
    }
    // In `$(info=1)` the `=` belongs to a reference.
    if name.matches(['(', '{']).count() != name.matches([')', '}']).count() {
        return None;
    }
    let name = expand_name(name, vars, effects);
    if effects.error.is_some() {
        return None;
    }
    // Keep trailing spaces. GNU make keeps them, and a later `let` bug
    // depends on that. Drop only the padding just after the operator.
    let value = trimmed[eq + 1..].trim_start();
    let operator = &trimmed[op_start..eq];
    if name == ".RECIPEPREFIX" {
        effects.unsupported(&name);
        return None;
    }
    if matches!(operator, "+" | "?") && is_built_in(&name, vars) {
        effects.unsupported(&format!("$({name})"));
        return None;
    }
    if let Some(old) = vars.get(&name)
        && matches!(operator, "+" | "?")
    {
        let mut joined = old.value.clone();
        if operator == "+" {
            let added = if old.immediate {
                expand(value, vars, effects, &mut Vec::new())
            } else {
                value.to_string()
            };
            if !joined.is_empty() && !added.is_empty() {
                joined.push(' ');
            }
            joined.push_str(&added);
        }
        return Some((name, old.immediate, joined));
    }
    if !operator.contains(':') {
        return Some((name, false, value.to_string()));
    }
    let expanded = expand(value, vars, effects, &mut Vec::new());
    // `:::=` expands now, but a later `+=` appends to it without expanding.
    if operator == ":::" {
        return Some((name, false, expanded.replace('$', "$$")));
    }
    Some((name, true, expanded))
}

/// The name of a variable that is set or undefined. It may contain references.
fn expand_name(name: &str, vars: &BTreeMap<String, Var>, effects: &mut Effects) -> String {
    let name = expand(name, vars, effects, &mut Vec::new());
    if name.is_empty() && effects.error.is_none() {
        effects.error = Some(format!("{}: *** empty variable name.  Stop.", effects.line));
    }
    name
}

/// True when a line ends with a backslash that is not escaped itself.
fn is_continued(line: &str) -> bool {
    let line = line.trim_end_matches('\r');
    (line.len() - line.trim_end_matches('\\').len()) % 2 == 1
}

/// What a line needs that is missing here. Ignoring it would print or define
/// something else than GNU make does.
fn unsupported_line(line: &str) -> Option<String> {
    let line = line.trim_end_matches('\r');
    if is_continued(line) {
        return Some("a line that ends with a backslash".to_string());
    }
    let first = line.split_whitespace().next()?;
    if UNSUPPORTED_DIRECTIVES.contains(&first)
        || (matches!(first, "export" | "private") && line.contains('='))
    {
        return Some(first.to_string());
    }
    let (name, _) = line.split_once("!=")?;
    (!name.trim().contains(|c: char| c.is_whitespace() || ":=#".contains(c)))
        .then(|| "!=".to_string())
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
            // The rest of the list as it is, with its blanks, like GNU make.
            let rest = words[..idx].iter().fold(list.trim_start(), |rest, word| {
                rest[word.len()..].trim_start()
            });
            bound.push((name.clone(), rest.to_string()));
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

fn expand(text: &str, vars: &BTreeMap<String, Var>, effects: &mut Effects, stack: &mut Vec<String>) -> String {
    if effects.depth == MAX_DEPTH {
        effects.error = Some(format!(
            "{}: *** References are nested too deeply.  Stop.",
            effects.line
        ));
        return String::new();
    }
    effects.depth += 1;
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() && effects.error.is_none() {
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
            if i == chars.len() {
                effects.unterminated(&inner, close);
                break;
            }
            i += 1;
            out.push_str(&expand_ref(&inner, open, vars, effects, stack));
            continue;
        }
        let name = chars[i + 1].to_string();
        out.push_str(&lookup(&name, vars, effects, stack));
        i += 2;
    }
    effects.depth -= 1;
    out
}

fn expand_ref(
    inner: &str,
    open: char,
    vars: &BTreeMap<String, Var>,
    effects: &mut Effects,
    stack: &mut Vec<String>,
) -> String {
    if let Some((name, args)) = function_call(inner, open) {
        if name == "let" && args.len() < 3 {
            effects.error = Some(format!(
                "{}: *** insufficient number of arguments ({}) to function 'let'.  Stop.",
                effects.line,
                args.len()
            ));
            return String::new();
        }
        return match name.as_str() {
            "let" => eval_let(&args, vars, effects, stack),
            "call" => eval_call(&args, vars, effects, stack),
            "info" => {
                let text = expand(args.first().map(String::as_str).unwrap_or(""), vars, effects, stack);
                if effects.error.is_none() {
                    effects.info.push_str(&text);
                    effects.info.push('\n');
                }
                String::new()
            }
            _ => lookup(&name, vars, effects, stack),
        };
    }
    if let Some(what) = unsupported_reference(inner) {
        effects.unsupported(&what);
        return String::new();
    }
    lookup(inner, vars, effects, stack)
}

/// What `$(inner)` needs that is missing here, if it is more than a variable name.
fn unsupported_reference(inner: &str) -> Option<String> {
    if let Some((word, _)) = inner.split_once(char::is_whitespace)
        && UNSUPPORTED_FUNCTIONS.contains(&word)
    {
        Some(format!("$({word} ...)"))
    } else if inner.contains('$') {
        Some("a computed variable name".to_string())
    } else if inner.split_once(':').is_some_and(|(_, rest)| rest.contains('=')) {
        Some("$(NAME:FROM=TO)".to_string())
    } else {
        None
    }
}

/// True for a variable that has a value in GNU make, but none here.
fn is_built_in(name: &str, vars: &BTreeMap<String, Var>) -> bool {
    BUILT_IN_VARIABLES
        .split(' ')
        .any(|built_in| built_in == name)
        && !vars.contains_key(name)
}

fn lookup(name: &str, vars: &BTreeMap<String, Var>, effects: &mut Effects, stack: &mut Vec<String>) -> String {
    let Some(var) = vars.get(name) else {
        if is_built_in(name, vars) {
            effects.unsupported(&format!("$({name})"));
        }
        return String::new();
    };
    if var.immediate {
        return var.value.clone();
    }
    if stack.iter().any(|seen| seen == name) {
        effects.error = Some(format!(
            "{}: *** Recursive variable '{name}' references itself (eventually).  Stop.",
            var.line
        ));
        return String::new();
    }
    stack.push(name.to_string());
    let value = expand(&var.value, vars, effects, stack);
    stack.pop();
    value
}

/// The function that `$(inner)` or `${inner}` calls, and its arguments.
fn function_call(inner: &str, open: char) -> Option<(String, Vec<String>)> {
    // Without a blank it is a variable: `$(info)` or `$(info,a)`.
    let (name, rest) = inner.split_once(char::is_whitespace)?;
    // The last argument that a function takes keeps its commas.
    let most = match name {
        "info" => 1,
        "let" => 3,
        "call" => usize::MAX,
        _ => return None,
    };
    let args = split_args(rest.trim_start(), open, most);
    Some((name.to_string(), args))
}

/// Split at the commas that are not inside a pair of the call's own brackets.
fn split_args(input: &str, open: char, most: usize) -> Vec<String> {
    let close = if open == '(' { ')' } else { '}' };
    let mut args = vec![String::new()];
    let mut depth = 0;
    for ch in input.chars() {
        if ch == ',' && depth == 0 && args.len() < most {
            args.push(String::new());
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
        }
        args.last_mut().expect("never empty").push(ch);
    }
    args
}

fn eval_let(args: &[String], vars: &BTreeMap<String, Var>, effects: &mut Effects, stack: &mut Vec<String>) -> String {
    let names_text = expand(args.first().map(String::as_str).unwrap_or(""), vars, effects, stack);
    let list_text = expand(args.get(1).map(String::as_str).unwrap_or(""), vars, effects, stack);
    let body = args.get(2).cloned().unwrap_or_default();
    let names = make_words(&names_text);
    let mut local = vars.clone();
    for (name, value) in let_bindings(&names, &list_text) {
        local.insert(
            name,
            Var {
                immediate: true,
                value,
                line: effects.line,
            },
        );
    }
    let mut nested = stack.clone();
    expand(&body, &local, effects, &mut nested)
}

fn eval_call(
    args: &[String],
    vars: &BTreeMap<String, Var>,
    effects: &mut Effects,
    stack: &mut Vec<String>,
) -> String {
    let fname = expand(
        args.first().map(String::as_str).unwrap_or(""),
        vars,
        effects,
        stack,
    );
    let fname = fname.trim();
    // GNU make runs the function then, even if a variable has the same name.
    if UNSUPPORTED_FUNCTIONS.contains(&fname) || matches!(fname, "call" | "info" | "let") {
        effects.unsupported(&format!("$(call {fname},...)"));
        return String::new();
    }
    let body = vars
        .get(fname)
        .map(|var| var.value.clone())
        .unwrap_or_default();
    let mut local = vars.clone();
    // An outer call may have had more arguments than this one.
    local.retain(|name, _| !name.bytes().all(|byte| byte.is_ascii_digit()));
    local.insert(
        "0".to_string(),
        Var {
            immediate: true,
            value: fname.to_string(),
            line: effects.line,
        },
    );
    for (i, arg) in args.iter().skip(1).enumerate() {
        let value = expand(arg, vars, effects, stack);
        local.insert(
            (i + 1).to_string(),
            Var {
                immediate: true,
                value,
                line: effects.line,
            },
        );
    }
    let mut nested = stack.clone();
    expand(&body, &local, effects, &mut nested)
}

/// The rest of an `undefine` line. GNU make takes all of it for one name.
fn undefined_name(line: &str) -> Option<&str> {
    let (word, name) = line.trim().split_once(char::is_whitespace)?;
    (word == "undefine").then_some(name.trim_start())
}

fn rule_target(line: &str) -> Option<String> {
    let (lhs, _) = line.trim().split_once(':')?;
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

/// Name and text of the first default makefile that exists. One that exists but
/// cannot be read is an error. Going on to the next name would run other rules.
fn read_default_makefile() -> Result<Option<(&'static str, String)>, String> {
    for name in ["GNUmakefile", "makefile", "Makefile"] {
        match fs::read_to_string(name) {
            Ok(text) => return Ok(Some((name, text))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                let reason = err.to_string();
                let reason = reason.split(" (os error").next().unwrap_or_default();
                return Err(format!("{name}: {reason}"));
            }
        }
    }
    Ok(None)
}

fn no_targets_message(program: &str) -> String {
    format!("{program}: *** No targets.  Stop.\n")
}

/// True when one of the names is given before a `--`. After it every argument is a file name.
fn given(args: &[String], names: [&str; 2]) -> bool {
    args.iter().take_while(|a| *a != "--").any(|a| names.contains(&a.as_str()))
}

/// Print a text and return the exit status. `print!` would panic on a full
/// device or a closed pipe.
fn print_text(mut out: impl std::io::Write, text: &str) -> i32 {
    if let Err(err) = out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        let reason = err.to_string();
        let reason = reason.split(" (os error").next().unwrap_or_default();
        eprintln!("make: write error: stdout: {reason}");
        return 1;
    }
    0
}

fn main() {
    let code = dispatch();
    if code != 0 {
        std::process::exit(code);
    }
}

fn dispatch() -> i32 {
    // Arguments are only compared with option names, so replaced bytes are harmless.
    let args: Vec<String> = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let prog = program_name();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("make");
    if given(&args, ["--help", "-h"]) {
        return print_text(std::io::stdout(), help_text());
    }
    if given(&args, ["--version", "-v"]) {
        return print_text(std::io::stdout(), version_text());
    }
    if args.len() > 1 {
        eprintln!("{name}: Try '{name} --help' for more information.");
        return 2;
    }
    let (makefile, text) = match read_default_makefile() {
        Ok(Some(found)) => found,
        Ok(None) => {
            eprintln!("{name}: *** No targets specified and no makefile found.  Stop.");
            return 2;
        }
        Err(message) => {
            eprintln!("{name}: {message}");
            return 2;
        }
    };
    let db = read_makefile(&text, environment());
    if !db.info.is_empty() && print_text(std::io::stdout(), &db.info) != 0 {
        return 1;
    }
    if let Some(error) = &db.error {
        eprintln!("{makefile}:{error}");
        return 2;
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

    fn apply_makefile(text: &str) -> Database {
        read_makefile(text, BTreeMap::new())
    }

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
    fn options_end_at_two_dashes() {
        let help = |line: &str| {
            let args: Vec<String> = line.split(' ').map(str::to_string).collect();
            given(&args, ["--help", "-h"])
        };
        assert!(help("x -c --help"));
        assert!(!help("x -c -- --help"));
    }

    #[test]
    fn a_failed_write_is_an_exit_status() {
        assert_eq!(print_text(Vec::new(), "text"), 0);
        // A slice that is too short stands for a full device.
        assert_eq!(print_text([0u8; 2].as_mut_slice(), "text"), 1);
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
    fn variables_get_the_value_gnu_make_gives_them() {
        for (text, value) in [
            ("A = 1\nB = x\nA += $(B)\nB = y", "1 y"),
            ("A := 1\nB = x\nA += $(B)\nB = y", "1 x"),
            ("A := a$$b\nA += c", "a$b c"),
            ("A =\nA += 2", "2"),
            ("A = 1\nA +=", "1"),
            ("A = 1\nA ?= 2", "1"),
            ("A =\nA ?= 2", ""),
            ("A ?= 2", "2"),
            ("N = A\nexport B $(N)\nA ?= 2", ""),
            ("A = 1\nunexport A", "1"),
            ("A :::= 2", "2"),
            ("all:A=1", ""),
            ("A = 1\nundefine A", ""),
            ("A = 1\nB = 2\nundefine A B", "1"),
            ("N = A\nA = 1\nundefine $(N)", ""),
            ("N = A\n$(N) = 1\n${N} += 2", "1 2"),
            ("\u{feff}A = 1", "1"),
            ("A = x # c", "x "),
            ("A = x\\#c", "x#c"),
            ("A = x\\\\#c", "x\\"),
            ("A = \\x", "\\x"),
            ("A = $x#(", ""),
            ("A = $(let q,#1,$(q))", "#1"),
        ] {
            let db = apply_makefile(&format!("{text}\n$(info [$(A)]) # $(info no)\n"));
            assert_eq!(db.info, format!("[{value}]\n"), "{text}");
        }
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
    fn the_last_let_name_keeps_the_blanks_of_the_rest() {
        let names = make_words("first rest");
        for (list, first, rest) in [
            ("a b  c", "a", "b  c"),
            (" a\t b \tc ", "a", "b \tc "),
            ("a  ", "a", ""),
            ("", "", ""),
        ] {
            let bound = let_bindings(&names, list);
            assert_eq!((bound[0].1.as_str(), bound[1].1.as_str()), (first, rest), "{list:?}");
        }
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
    fn endless_references_are_errors() {
        let recursive =
            |line, name| format!("{line}: *** Recursive variable '{name}' references itself (eventually).  Stop.");
        for (text, error) in [
            ("A = $(B)\nB = $(A)\n$(info x$(A))\n", recursive(1, "A")),
            ("\nA = $(A)\nC := $(A)$(info late)\n$(info later)\n", recursive(2, "A")),
            (
                "f = $(call f)$(call f)\n$(info $(call f))\n",
                "2: *** References are nested too deeply.  Stop.".to_string(),
            ),
        ] {
            let db = apply_makefile(text);
            assert_eq!(db.error, Some(error), "{text}");
            assert_eq!(db.info, "", "{text}");
        }
        assert_eq!(apply_makefile("A = 1\nA := $(A)2\n$(info $(A))\n").info, "12\n");
    }

    #[test]
    fn long_reference_chains_are_expanded() {
        let mut text = "v0 = end\n".to_string();
        for n in 1..500 {
            text.push_str(&format!("v{n} = $(v{})\n", n - 1));
        }
        text.push_str("$(info $(v499))\n");
        assert_eq!(apply_makefile(&text).info, "end\n");
    }

    #[test]
    fn unsupported_syntax_stops_before_wrong_output() {
        for (line, what) in [
            ("ifeq (a,b)", "ifeq"),
            ("define X", "define"),
            ("  include x", "include"),
            ("export A = 1", "export"),
            ("A != date", "!="),
            ("A = a \\", "a line that ends with a backslash"),
            ("$(info $(if a,b))", "$(if ...)"),
            ("A := $(B$(C))", "a computed variable name"),
            ("$(info $(A:a=b))", "$(NAME:FROM=TO)"),
            ("$(info $(CURDIR))", "$(CURDIR)"),
            ("CC ?= gcc", "$(CC)"),
            ("RM += -r", "$(RM)"),
            (".RECIPEPREFIX = >", ".RECIPEPREFIX"),
            ("$(info $(call info,x))", "$(call info,...)"),
            ("$(info $(call origin,A))", "$(call origin,...)"),
        ] {
            let db = apply_makefile(&format!("$(info before)\n{line}\n$(info after)\n"));
            assert_eq!(db.info, "before\n", "{line}");
            let error = format!("2: *** {what} is not supported yet.  Stop.");
            assert_eq!(db.error, Some(error), "{line}");
        }
        for (line, error) in [
            ("$(info x", "1: *** unterminated call to function 'info': missing ')'.  Stop."),
            ("A := ${x", "1: *** unterminated variable reference.  Stop."),
            ("x", "1: *** missing separator.  Stop."),
            ("$(E) = 1", "1: *** empty variable name.  Stop."),
            ("A B := 1", "1: *** empty variable name.  Stop."),
            ("$(let a,1,x) = 1", "1: *** missing separator.  Stop."),
            (
                "$(let a,1)",
                "1: *** insufficient number of arguments (2) to function 'let'.  Stop.",
            ),
        ] {
            let db = apply_makefile(&format!("{line}\n$(info after)\n"));
            assert_eq!((db.info.as_str(), db.error.as_deref()), ("", Some(error)), "{line}");
        }
        let recipe = "all:\n\techo a \\\nifeq \\\n\tb\n$(info end)\n";
        assert_eq!(apply_makefile(recipe).info, "end\n");
        for line in [
            "export A",
            "all: ; [ a != b ]",
            "all:\n\tdefine",
            "A = a\\\\",
            "if = 1",
        ] {
            assert_eq!(apply_makefile(line).error, None, "{line}");
        }
    }

    #[test]
    fn variables_of_the_environment_are_set_before() {
        let path = || environment().into_iter().filter(|(name, _)| name == "PATH");
        assert_eq!(path().count(), 1);
        for (text, value) in [
            ("", "x"),
            ("PATH ?= 1", "x"),
            ("PATH += 1", "x 1"),
            ("PATH = 1", "1"),
        ] {
            let mut vars: BTreeMap<String, Var> = path().collect();
            vars.get_mut("PATH").unwrap().value = "$(B)".to_string();
            let text = format!("{text}\nB = x\n$(info $(PATH))\n");
            assert_eq!(read_makefile(&text, vars).info, format!("{value}\n"));
        }
        assert_eq!(
            apply_makefile("CC = gcc\nCC += -g\n$(info $(CC))\n").info,
            "gcc -g\n"
        );
    }

    #[test]
    fn a_line_with_a_tab_is_a_recipe_only_after_a_rule() {
        for (text, value) in [
            ("\tA = 1# c", "1"),
            ("all:\nB = 2\n\tA = 1", "1"),
            ("all:\n$(info b)\n\tA = 1", "1"),
            ("all: B = 2\n\tA = 1", "1"),
            ("all:\n\n# c\n\tA = 1", ""),
            ("all: ; b=2\n\tA = 1", ""),
            ("$(E)all:\n\tA = 1", ""),
            ("$(E) all: b\n\tA = 1", ""),
        ] {
            let info = apply_makefile(&format!("{text}\n$(info [$(A)])\n")).info;
            assert!(info.ends_with(&format!("[{value}]\n")), "{text}: {info}");
        }
        let error = "1: *** recipe commences before first target.  Stop.";
        assert_eq!(apply_makefile("\tall: b\n").error.as_deref(), Some(error));
        assert_eq!(apply_makefile("\t# c\n\t\n").error, None);
        let goal = apply_makefile("T = x y\n$(T): z\n");
        assert_eq!(default_goal(&goal), Some("x"));
    }

    #[test]
    fn append_follows_the_kind_of_the_variable() {
        let info = |text: &str| apply_makefile(text).info;
        assert_eq!(info("A := x\nA += $(E)\n$(info [$(A)])\n"), "[x]\n");
        assert_eq!(info("A := $$\nA += y\n$(info [$(A)])\n"), "[$ y]\n");
        assert_eq!(info("A :::= x$$y\nA += $(E)\nE = 5\n$(info [$(A)])\n"), "[x$y 5]\n");
        let own = apply_makefile("A :::= x\nA += $(A)\n$(info [$(A)])\n");
        assert!(own.error.is_some_and(|error| error.contains("references itself")));
    }

    #[test]
    fn commas_split_only_the_arguments_a_function_takes() {
        let info = |text: &str| apply_makefile(text).info;
        assert_eq!(info("$(info $(let a b,1 2,$b,$a))\n"), "2,1\n");
        assert_eq!(info("F = $1-$2\n$(info $(call F,(a,b),c))\n"), "(a,b)-c\n");
        assert_eq!(info("F = $1-$2\n$(info ${call F,(a,b),c})\n"), "(a-b)\n");
        assert_eq!(info("$(info   a, b)\n"), "a, b\n");
        // A function name needs a blank after it, and blanks are part of a variable name.
        assert_eq!(
            info("info,a = 1\nA = 2\n$(info $(info,a)$( A)$(A ))\n"),
            "1\n"
        );
    }

    #[test]
    fn a_call_does_not_see_the_arguments_of_its_caller() {
        let text = "F = $(call G,x)\nG = $1-$2-$0\n$(info $(call F,1,2))\n";
        assert_eq!(apply_makefile(text).info, "x--G\n");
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
