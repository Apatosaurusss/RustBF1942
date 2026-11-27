//! Interpreter for the Refractor `.con` / `.inc` / `.tweak` script language.
//!
//! Supported: `rem`, `beginRem`/`endRem`, `if`/`elseIf`/`else`/`endIf`,
//! `run` and `include` with arguments (v_arg1..v_argN), `const`, `var`,
//! variable assignment and substitution, quoted strings and
//! `Object.method arg...` command dispatch (case-insensitive).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use super::parse_f64_exact;
use crate::path::{self, iequals};
use crate::vfs::Vfs;
use crate::{log_debug, log_error, log_warn};

pub type Args = Vec<String>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallSite {
    pub file: String,
    pub line: usize,
}

/// A command handler. `args` are already variable-substituted; for an
/// `ns.*` fallback handler, `args[0]` is the lower-cased method name.
pub type Handler = Box<dyn FnMut(&[String], &CallSite)>;

/// Split a single script line into tokens, honouring double quotes.
pub fn tokenize(line: &str) -> Args {
    let mut out = Args::new();
    let mut cur = String::new();
    let (mut in_quote, mut have) = (false, false);
    for c in line.chars() {
        if c == '"' {
            in_quote = !in_quote;
            have = true;
            continue;
        }
        if !in_quote && matches!(c, ' ' | '\t' | '\r') {
            if have {
                out.push(std::mem::take(&mut cur));
                have = false;
            }
            continue;
        }
        cur.push(c);
        have = true;
    }
    if have {
        out.push(cur);
    }
    out
}

#[derive(Default)]
struct Scope {
    file: String,
    dir: String,
    vars: HashMap<String, String>,
}

impl Scope {
    fn with_args(file: String, dir: String, args: &[String]) -> Scope {
        let vars = args.iter().enumerate().map(|(i, a)| (format!("v_arg{}", i + 1), a.clone())).collect();
        Scope { file, dir, vars }
    }
}

pub struct ConInterpreter {
    vfs: Rc<RefCell<Vfs>>,
    commands: HashMap<String, Handler>,
    /// `const` values and variables declared at top level.
    globals: HashMap<String, String>,
    unhandled: BTreeMap<String, usize>,
    errors: usize,
    depth: usize,
}

impl ConInterpreter {
    /// The interpreter shares the VFS so command handlers (e.g.
    /// `fileManager.mountArchive`) can mount archives while scripts run.
    pub fn new(vfs: Rc<RefCell<Vfs>>) -> ConInterpreter {
        ConInterpreter {
            vfs,
            commands: HashMap::new(),
            globals: HashMap::new(),
            unhandled: BTreeMap::new(),
            errors: 0,
            depth: 0,
        }
    }

    pub fn vfs(&self) -> &Rc<RefCell<Vfs>> {
        &self.vfs
    }

    /// Register a handler for "object.method", or "object.*" as a fallback for a namespace.
    pub fn register_command(&mut self, name: &str, h: impl FnMut(&[String], &CallSite) + 'static) {
        self.commands.insert(name.to_ascii_lowercase(), Box::new(h));
    }

    pub fn run_file(&mut self, p: &str, args: &[String]) -> bool {
        let src = self.vfs.borrow().read_text(p);
        let Some(src) = src else {
            log_warn!("con: file not found: {p}");
            self.errors += 1;
            return false;
        };
        let file = path::normalize(p);
        let dir = path::parent(&file);
        let mut scope = Scope::with_args(file, dir, args);
        self.execute(&src, &mut scope);
        true
    }

    pub fn run_string(&mut self, source: &str, virtual_file: &str, args: &[String]) {
        let mut scope = Scope::with_args(virtual_file.to_string(), String::new(), args);
        self.execute(source, &mut scope);
    }

    /// Commands no handler took, with how often each was seen (compatibility to-do list).
    pub fn unhandled_commands(&self) -> &BTreeMap<String, usize> {
        &self.unhandled
    }

    pub fn error_count(&self) -> usize {
        self.errors
    }

    pub fn variable(&self, name: &str) -> String {
        self.globals.get(&name.to_ascii_lowercase()).cloned().unwrap_or_default()
    }

    fn substitute(&self, tok: &str, scope: &Scope) -> String {
        let key = tok.to_ascii_lowercase();
        if key.starts_with("v_") || key.starts_with("c_") {
            if let Some(v) = scope.vars.get(&key).or_else(|| self.globals.get(&key)) {
                return v.clone();
            }
            // Refractor: an unset v_argN evaluates to an empty string.
            if key.starts_with("v_arg") {
                return String::new();
            }
        }
        tok.to_string()
    }

    fn eval_condition(&self, t: &[String], start: usize, scope: &Scope) -> bool {
        if t.len() < start + 1 {
            return false;
        }
        let lhs = self.substitute(&t[start], scope);
        if t.len() < start + 3 {
            return !lhs.is_empty() && lhs != "0"; // bare truthiness
        }
        let op = t[start + 1].as_str();
        let rhs = self.substitute(&t[start + 2], scope);
        if let (Some(a), Some(b)) = (parse_f64_exact(&lhs), parse_f64_exact(&rhs)) {
            match op {
                "==" => return a == b,
                "!=" => return a != b,
                "<" => return a < b,
                ">" => return a > b,
                "<=" => return a <= b,
                ">=" => return a >= b,
                _ => {}
            }
        }
        match op {
            "==" => iequals(&lhs, &rhs),
            "!=" => !iequals(&lhs, &rhs),
            _ => {
                log_warn!("con: unsupported operator '{op}'");
                false
            }
        }
    }

    fn execute(&mut self, source: &str, scope: &mut Scope) {
        self.depth += 1;
        if self.depth > 64 {
            log_error!("con: recursion limit hit in {}", scope.file);
            self.errors += 1;
            self.depth -= 1;
            return;
        }

        // Condition stack: each frame tracks whether the current branch runs and
        // whether any branch in the chain has already been taken.
        struct Frame {
            parent_active: bool,
            active: bool,
            taken: bool,
        }
        let mut conds: Vec<Frame> = Vec::new();
        let active = |conds: &[Frame]| conds.last().map_or(true, |f| f.parent_active && f.active);
        let mut in_block_comment = false;

        for (i, raw) in source.split('\n').enumerate() {
            let t = tokenize(raw);
            if t.is_empty() {
                continue;
            }
            let kw = t[0].to_ascii_lowercase();
            let site = CallSite { file: scope.file.clone(), line: i + 1 };

            if in_block_comment {
                if kw == "endrem" {
                    in_block_comment = false;
                }
                continue;
            }
            match kw.as_str() {
                "rem" => continue,
                "beginrem" => {
                    in_block_comment = true;
                    continue;
                }
                "if" => {
                    let parent = active(&conds);
                    let c = parent && self.eval_condition(&t, 1, scope);
                    conds.push(Frame { parent_active: parent, active: c, taken: c });
                    continue;
                }
                "elseif" | "else" | "endif" => {
                    if conds.is_empty() {
                        let name = match kw.as_str() {
                            "elseif" => "elseIf",
                            "else" => "else",
                            _ => "endIf",
                        };
                        log_warn!("{}:{}: {name} without if", site.file, site.line);
                        self.errors += 1;
                        continue;
                    }
                    if kw == "endif" {
                        conds.pop();
                        continue;
                    }
                    let (parent, taken) = {
                        let f = conds.last().unwrap();
                        (f.parent_active, f.taken)
                    };
                    let c = if kw == "else" { !taken } else { parent && !taken && self.eval_condition(&t, 1, scope) };
                    let f = conds.last_mut().unwrap();
                    f.active = c;
                    f.taken = taken || c;
                    continue;
                }
                _ => {}
            }
            if !active(&conds) {
                continue;
            }
            self.execute_line(&t, &kw, scope, &site);
        }
        if !conds.is_empty() {
            log_warn!("{}: {} unterminated if block(s)", scope.file, conds.len());
            self.errors += 1;
        }
        self.depth -= 1;
    }

    fn run_nested(&mut self, t: &[String], scope: &Scope, site: &CallSite) {
        if t.len() < 2 {
            log_warn!("{}:{}: {} needs a file", site.file, site.line, t[0]);
            self.errors += 1;
            return;
        }
        let target = self.substitute(&t[1], scope);
        // Paths are relative to the calling file's directory, falling back to the VFS root.
        // BF1942 scripts often omit the extension (`run Init/Terrain`), so ".con" is tried as well.
        let with_ext = format!("{target}.con");
        let candidates = [
            path::join(&scope.dir, &target),
            path::join(&scope.dir, &with_ext),
            path::normalize(&target),
            path::normalize(&with_ext),
        ];
        let src = {
            let vfs = self.vfs.borrow();
            let resolved = candidates.iter().find(|c| vfs.exists(c)).unwrap_or(&candidates[0]).clone();
            vfs.read_text(&resolved).map(|s| (resolved, s))
        };
        let Some((resolved, src)) = src else {
            log_warn!("{}:{}: {} target not found: {target}", site.file, site.line, t[0]);
            self.errors += 1;
            return;
        };
        let args: Args = t[2..].iter().map(|a| self.substitute(a, scope)).collect();
        let dir = path::parent(&resolved);
        let mut child = Scope::with_args(resolved, dir, &args);
        self.execute(&src, &mut child);
    }

    fn execute_line(&mut self, t: &[String], kw: &str, scope: &mut Scope, site: &CallSite) {
        if kw == "run" || kw == "include" {
            self.run_nested(t, scope, site);
            return;
        }

        // const C_NAME = value  /  var v_name [= value]
        if kw == "const" || kw == "var" {
            if t.len() < 2 {
                self.errors += 1;
                return;
            }
            let name = t[1].to_ascii_lowercase();
            let value = if t.len() >= 4 && t[2] == "=" { self.substitute(&t[3], scope) } else { String::new() };
            if kw == "const" {
                self.globals.insert(name, value);
            } else {
                scope.vars.insert(name, value);
            }
            return;
        }
        // v_name = value  (also captures `v_name = Object.getter` as a literal for now)
        if t.len() >= 3 && t[1] == "=" && (kw.starts_with("v_") || kw.starts_with("c_")) {
            let value = self.substitute(&t[2], scope);
            if scope.vars.contains_key(kw) || !self.globals.contains_key(kw) {
                scope.vars.insert(kw.to_string(), value);
            } else {
                self.globals.insert(kw.to_string(), value);
            }
            return;
        }

        let args: Args = t[1..].iter().map(|a| self.substitute(a, scope)).collect();

        if let Some(h) = self.commands.get_mut(kw) {
            h(&args, site);
            return;
        }
        if let Some(dot) = kw.find('.') {
            if let Some(h) = self.commands.get_mut(&format!("{}.*", &kw[..dot])) {
                let mut with_method = Vec::with_capacity(args.len() + 1);
                with_method.push(kw[dot + 1..].to_string());
                with_method.extend(args);
                h(&with_method, site);
                return;
            }
        }
        *self.unhandled.entry(kw.to_string()).or_insert(0) += 1;
        log_debug!("{}:{}: unhandled command {}", site.file, site.line, t[0]);
    }
}
