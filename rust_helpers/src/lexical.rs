//! Snapshot-local type scopes. This is deliberately not a Rust compiler resolver.
use proc_macro2::Span;
use serde::Serialize;
use std::collections::BTreeMap;
use syn::{GenericParam, Generics, Item, UseTree};

/// A serialized lexical scope with its snapshot-local ID, parent, kind and module.
///
/// IDs include source coordinates and are not stable identities across edits.
#[derive(Debug, Serialize)]
pub struct ScopeRecord {
    id: String,
    parent_id: Option<String>,
    kind: String,
    module_key: String,
}

struct Frame {
    id: String,
    module: bool,
    bindings: BTreeMap<String, Option<String>>,
    glob: bool,
}

/// Conservative type-name bindings for a balanced traversal of authored syntax.
///
/// Serialization retains every entered scope, unless records were discarded, and
/// omits the active traversal stack.
/// Imports, aliases, duplicate bindings and generic type parameters do not establish
/// nominal ownership; this inventory does not expand macros or resolve Rust paths.
///
/// # Ownership decision
///
/// Own scope IDs and name bindings rather than borrowing them from the input AST
/// or introducing shared storage. The active traversal stack and retained output
/// records have different lifetimes, so IDs and parent IDs are deliberately cloned;
/// records remain usable after their frames are popped. Lookups borrow stored names
/// instead of allocating copies. This favors straightforward lifetimes and traversal
/// over minimizing allocations. Revisit interning or shared ownership only if
/// profiling representative workloads shows these allocations are a meaningful cost;
/// no claim of measured allocation optimality is made.
#[derive(Serialize)]
pub struct Scopes {
    /// `None` once [`Self::discard_records`] stops recording.
    #[serde(skip_serializing_if = "Option::is_none")]
    lexical_scopes: Option<Vec<ScopeRecord>>,
    #[serde(skip)]
    frames: Vec<Frame>,
}

impl Default for Scopes {
    fn default() -> Self {
        Self {
            lexical_scopes: Some(Vec::new()),
            frames: Vec::new(),
        }
    }
}

impl Scopes {
    /// Stop recording entered scopes and leave `lexical_scopes` out of
    /// serialization. Lookups are unaffected.
    pub fn discard_records(&mut self) {
        self.lexical_scopes = None;
    }

    /// Push a scope, recording its parent and prebinding its immediate items.
    ///
    /// `kind == "module"` establishes a module lookup boundary. Call [`Self::leave`]
    /// after visiting this scope; pass only its immediate items, not descendants.
    pub fn enter<'a>(
        &mut self,
        kind: &str,
        span: Span,
        module: &str,
        items: impl Iterator<Item = &'a Item>,
    ) {
        let start = span.start();
        let id = format!("{module}::@{kind}_{}_{}", start.line, start.column);
        let parent_id = self.frames.last().map(|frame| frame.id.clone());
        let mut frame = Frame {
            id: id.clone(),
            module: kind == "module",
            bindings: BTreeMap::new(),
            glob: false,
        };
        for item in items {
            frame.bind_item(item, module);
        }
        if let Some(records) = &mut self.lexical_scopes {
            records.push(ScopeRecord {
                id,
                parent_id,
                kind: kind.into(),
                module_key: module.into(),
            });
        }
        self.frames.push(frame);
    }

    /// Shadow type names with generic parameters in the current scope.
    ///
    /// Lifetimes and const parameters do not bind type names. With no active scope,
    /// this is a no-op.
    pub fn generics(&mut self, generics: &Generics) {
        if let Some(frame) = self.frames.last_mut() {
            for parameter in &generics.params {
                if let GenericParam::Type(ty) = parameter {
                    frame.bindings.insert(ty.ident.to_string(), None);
                }
            }
        }
    }

    /// Pop the active scope without removing its serialized record.
    ///
    /// Calling this on an empty stack is a no-op.
    pub fn leave(&mut self) {
        self.frames.pop();
    }

    /// Look up an unambiguous authored struct or enum's qualified owner name.
    ///
    /// Lookup stops at a shadowing binding, glob import or module boundary.
    /// `None` means unknown or blocked, not proof that the name has no owner.
    pub fn owner(&self, name: &str) -> Option<&str> {
        for frame in self.frames.iter().rev() {
            if let Some(owner) = frame.bindings.get(name) {
                return owner.as_deref();
            }
            if frame.module || frame.glob {
                break;
            }
        }
        None
    }

    /// Whether an unknown binding or glob import blocks outward lookup of `name`.
    ///
    /// A known binding wins over a glob in the same scope. `false` does not imply
    /// that [`Self::owner`] can resolve the name: it may simply be absent.
    pub fn blocked(&self, name: &str) -> bool {
        for frame in self.frames.iter().rev() {
            if let Some(owner) = frame.bindings.get(name) {
                return owner.is_none();
            }
            if frame.glob {
                return true;
            }
            if frame.module {
                break;
            }
        }
        false
    }

    /// Qualify a declaration by the active non-module scope, or by `module`.
    ///
    /// This constructs a snapshot-local name; it does not validate a declaration
    /// or establish its externally reachable Rust path.
    pub fn declaration_name(&self, module: &str, name: &str) -> String {
        match self.frames.last() {
            Some(frame) if !frame.module => format!("{}::{name}", frame.id),
            _ => format!("{module}::{name}"),
        }
    }
}

impl Frame {
    fn bind_item(&mut self, item: &Item, module: &str) {
        let (name, nominal) = match item {
            Item::Struct(item) => (&item.ident, true),
            Item::Enum(item) => (&item.ident, true),
            Item::Type(item) => (&item.ident, false),
            Item::Trait(item) => (&item.ident, false),
            Item::Union(item) => (&item.ident, false),
            Item::Mod(item) => (&item.ident, false),
            Item::Use(item) => {
                imports(&item.tree, self);
                return;
            }
            _ => return,
        };
        let owner =
            nominal.then(|| format!("{}::{name}", if self.module { module } else { &self.id }));
        bind(&mut self.bindings, name.to_string(), owner);
    }
}

fn bind(bindings: &mut BTreeMap<String, Option<String>>, name: String, owner: Option<String>) {
    use std::collections::btree_map::Entry;
    match bindings.entry(name) {
        Entry::Vacant(entry) => {
            entry.insert(owner);
        }
        Entry::Occupied(mut entry) => {
            entry.insert(None);
        }
    }
}

fn imports(tree: &UseTree, frame: &mut Frame) {
    match tree {
        UseTree::Path(path) => imports(&path.tree, frame),
        UseTree::Name(name) => bind(&mut frame.bindings, name.ident.to_string(), None),
        UseTree::Rename(rename) => bind(&mut frame.bindings, rename.rename.to_string(), None),
        UseTree::Glob(_) => frame.glob = true,
        UseTree::Group(group) => group.items.iter().for_each(|tree| imports(tree, frame)),
    }
}
