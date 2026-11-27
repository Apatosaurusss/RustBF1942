//! Template namespaces: `ObjectTemplate.*`, `GeometryTemplate.*`,
//! `WeaponTemplate.*`, `AiTemplate.*`, `LodSelectorTemplate.*`, ...
//! All share the create / activeSafe / active / <property> pattern.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::interpreter::{Args, CallSite, ConInterpreter};
use crate::{log_debug, log_warn};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Property {
    /// Lower-cased method name, e.g. "geometry", "addtemplate".
    pub name: String,
    pub args: Args,
}

/// A Refractor ObjectTemplate: the data definition every in-game object
/// (vehicles, weapons, bundles, effects...) is instanced from.
#[derive(Clone, Debug, Default)]
pub struct ObjectTemplate {
    /// e.g. PlayerControlObject, GenericFireArm, Bundle (empty for AiTemplate).
    pub kind: String,
    /// Unique, case-insensitive; original spelling.
    pub name: String,
    /// In declaration order; repeats preserved.
    pub properties: Vec<Property>,
    /// From addTemplate (lower-cased names).
    pub children: Vec<String>,
}

impl ObjectTemplate {
    /// The last occurrence of a property.
    pub fn find(&self, prop: &str) -> Option<&Property> {
        let key = prop.to_ascii_lowercase();
        self.properties.iter().rev().find(|p| p.name == key)
    }
}

pub struct TemplateRegistry {
    ns: String,
    templates: BTreeMap<String, ObjectTemplate>,
    active: Option<String>,
}

impl TemplateRegistry {
    pub fn new(ns: &str) -> TemplateRegistry {
        TemplateRegistry { ns: ns.to_string(), templates: BTreeMap::new(), active: None }
    }

    /// A shared registry bound to `con` as the `<ns>.*` handler.
    pub fn bound(ns: &str, con: &mut ConInterpreter) -> Rc<RefCell<TemplateRegistry>> {
        let reg = Rc::new(RefCell::new(TemplateRegistry::new(ns)));
        let r = reg.clone();
        con.register_command(&format!("{ns}.*"), move |a, s| r.borrow_mut().handle(a, s));
        reg
    }

    pub fn name(&self) -> &str {
        &self.ns
    }

    pub fn get(&self, name: &str) -> Option<&ObjectTemplate> {
        self.templates.get(&name.to_ascii_lowercase())
    }

    /// All templates, keyed by lower-cased name.
    pub fn all(&self) -> &BTreeMap<String, ObjectTemplate> {
        &self.templates
    }

    pub fn active(&self) -> Option<&ObjectTemplate> {
        self.templates.get(self.active.as_ref()?)
    }

    pub fn handle(&mut self, a: &[String], s: &CallSite) {
        let method = a[0].as_str(); // already lower-cased by the interpreter
        let ns = &self.ns;

        if method == "create" || method == "activesafe" {
            // Most namespaces use `create <type> <name>`; AiTemplate uses `create <name>`.
            if a.len() < 2 {
                log_warn!("{}:{}: {ns}.{method} needs a name", s.file, s.line);
                return;
            }
            let (kind, name) = if a.len() >= 3 { (a[1].as_str(), a[2].as_str()) } else { ("", a[1].as_str()) };
            let key = name.to_ascii_lowercase();
            let exists = self.templates.contains_key(&key);
            if !exists || method == "create" {
                if exists {
                    log_debug!("{}:{}: redefining template {name}", s.file, s.line);
                }
                self.templates.insert(
                    key.clone(),
                    ObjectTemplate { kind: kind.to_string(), name: name.to_string(), ..Default::default() },
                );
            }
            self.active = Some(key);
            return;
        }
        if method == "active" {
            if a.len() < 2 {
                return;
            }
            let key = a[1].to_ascii_lowercase();
            if self.templates.contains_key(&key) {
                self.active = Some(key);
            } else {
                log_warn!("{}:{}: {ns}.active unknown template {}", s.file, s.line, a[1]);
                self.active = None;
            }
            return;
        }
        let Some(t) = self.active.as_ref().and_then(|k| self.templates.get_mut(k)) else {
            log_warn!("{}:{}: {ns}.{method} with no active template", s.file, s.line);
            return;
        };
        if method == "addtemplate" && a.len() >= 2 {
            t.children.push(a[1].to_ascii_lowercase());
        }
        t.properties.push(Property { name: method.to_string(), args: a[1..].to_vec() });
    }
}
