//! Which calls of a test reach a function of the project's test code that
//! checks: its `checking_helper_call_count`.
//!
//! Calls are resolved by name, from the keys the facts helper records for a
//! body's calls by path (`qualifier::name` after the file's imports, or a
//! bare `name` the file does not import). Each step below either finds
//! candidates or passes to the next; a step with more than one candidate
//! resolves nothing.
//!
//! - A bare name: a function declared in a function body that encloses the
//!   call (the innermost such body); then a free function of the caller's
//!   module in the same file; then a free function of a module the file
//!   glob-imports, in the same file and then in the files of the same target.
//! - A qualified name: a free function of a module whose last name is the
//!   qualifier, or a method of a type whose last name is the qualifier, in the
//!   same file and then in the files of the same target. `self`, `super` and
//!   `crate` admit a free function of any module, and `Self` a method of the
//!   caller's own type; so do `self`, `super` and `crate` globs.
//!
//! The files of a target are those its root reaches through `mod`
//! declarations. Every function of them is a candidate, so a function of
//! project code that shares a helper's name keeps a call from resolving to
//! the helper. A function declared in another function's body is a
//! candidate only for calls inside that body. A call credits the test when it
//! resolves to a function of test code that checks, directly or through calls
//! resolved the same way; a cycle of calls with no check credits nothing.
use std::collections::{BTreeSet, HashMap};

use crate::facts::{CodeClass, FileFacts, FunctionFact, TestFact};

/// A function of the measured files, as name resolution sees it.
struct Function<'f> {
    file: usize,
    fact: &'f FunctionFact,
    /// The last name of its type for a method, else of its module.
    scope: &'f str,
    method: bool,
    /// The function whose body declares it.
    enclosing: Option<usize>,
}

/// Where a call is made.
struct Caller<'c> {
    file: usize,
    module_key: &'c str,
    /// A line of the caller's body, which every body enclosing it spans.
    end_line: usize,
    /// The last name of the caller's type, for a method.
    owner: Option<&'c str>,
}

/// The functions of a set of files and which of them check.
pub(super) struct Helpers<'f> {
    files: HashMap<&'f str, usize>,
    functions: Vec<Function<'f>>,
    by_name: HashMap<&'f str, Vec<usize>>,
    /// For each file, the files of every target that reaches it.
    targets: Vec<BTreeSet<usize>>,
    /// For each file, the last names of the modules it glob-imports.
    globs: Vec<Vec<&'f str>>,
    /// For each function, whether it is test code that checks.
    checking: Vec<bool>,
}

impl<'f> Helpers<'f> {
    pub(super) fn new(facts: &'f [FileFacts]) -> Self {
        let mut files = HashMap::new();
        let facts = facts
            .iter()
            .filter(|fact| files.insert(fact.path.as_str(), files.len()).is_none())
            .collect::<Vec<_>>();
        let mut helpers = Self {
            targets: targets(&facts, &files),
            globs: facts.iter().map(|fact| globs(fact)).collect(),
            files,
            functions: functions(&facts),
            by_name: HashMap::new(),
            checking: Vec::new(),
        };
        for (index, function) in helpers.functions.iter().enumerate() {
            let name = function.fact.name.as_str();
            helpers.by_name.entry(name).or_default().push(index);
        }
        helpers.checking = helpers.checking(&facts);
        helpers
    }

    /// The calls in `test`'s own body that resolve to a function of test code
    /// that checks.
    pub(super) fn checking_calls(&self, fact: &FileFacts, test: &TestFact) -> usize {
        let Some(&file) = self.files.get(fact.path.as_str()) else {
            return 0;
        };
        let caller = Caller {
            file,
            module_key: &test.module_key,
            end_line: test.end_line,
            owner: None,
        };
        let resolved = test
            .calls
            .iter()
            .filter_map(|key| self.resolve(&caller, key));
        resolved.filter(|&function| self.checking[function]).count()
    }

    /// Whether each function is test code that checks: directly, or through a
    /// call that resolves to one that does.
    fn checking(&self, facts: &[&FileFacts]) -> Vec<bool> {
        let test_code = self.functions.iter().map(|function| {
            let lines = (function.fact.start_line, function.fact.end_line);
            facts[function.file].class_of_lines(lines.0, lines.1) != CodeClass::Project
        });
        let test_code = test_code.collect::<Vec<_>>();
        let calls = (0..self.functions.len()).map(|index| {
            if test_code[index] {
                self.callees(index)
            } else {
                Vec::new()
            }
        });
        let calls = calls.collect::<Vec<_>>();
        let direct = self.functions.iter().zip(&test_code);
        let direct =
            direct.map(|(function, test_code)| *test_code && function.fact.check_count > 0);
        spread(direct.collect(), &calls)
    }

    /// The functions the calls of function `index` resolve to.
    fn callees(&self, index: usize) -> Vec<usize> {
        let caller = self.caller(index);
        let keys = self.functions[index].fact.calls.iter();
        keys.filter_map(|key| self.resolve(&caller, key)).collect()
    }

    fn caller(&self, index: usize) -> Caller<'f> {
        let function = &self.functions[index];
        Caller {
            file: function.file,
            module_key: &function.fact.module_key,
            end_line: function.fact.end_line,
            owner: function.method.then_some(function.scope),
        }
    }

    /// The one function `key` names for `caller`, if the steps find one.
    fn resolve(&self, caller: &Caller<'_>, key: &str) -> Option<usize> {
        let (qualifier, name) = key
            .rsplit_once("::")
            .map_or((None, key), |(qualifier, name)| (Some(qualifier), name));
        let named = self.by_name.get(name)?;
        let reachable = |function: &&usize| {
            let file = self.functions[**function].file;
            self.targets[caller.file].contains(&file)
        };
        let candidates = named.iter().filter(reachable).copied().collect::<Vec<_>>();
        let step = match qualifier {
            None => self.bare(caller, &candidates),
            Some(qualifier) => self.in_file_first(caller, &candidates, |function| {
                admits(qualifier, function, caller)
            }),
        };
        match step.as_slice() {
            [function] => Some(*function),
            _ => None,
        }
    }

    /// The first step that finds candidates for a bare name.
    fn bare(&self, caller: &Caller<'_>, candidates: &[usize]) -> Vec<usize> {
        let nested = self.enclosed(caller, candidates);
        if !nested.is_empty() {
            return nested;
        }
        let own_module = candidates.iter().copied().filter(|&index| {
            let function = &self.functions[index];
            function.file == caller.file
                && function.enclosing.is_none()
                && !function.method
                && function.fact.module_key == caller.module_key
        });
        let own_module = own_module.collect::<Vec<_>>();
        if !own_module.is_empty() {
            return own_module;
        }
        let globs = &self.globs[caller.file];
        self.in_file_first(caller, candidates, |function| {
            globs.iter().any(|glob| admits(glob, function, caller))
        })
    }

    /// The candidates declared in the innermost body that encloses the call.
    fn enclosed(&self, caller: &Caller<'_>, candidates: &[usize]) -> Vec<usize> {
        let encloser = |index: usize| {
            let function = &self.functions[index];
            let enclosing = self.functions[function.enclosing?].fact;
            let spans =
                enclosing.start_line <= caller.end_line && caller.end_line <= enclosing.end_line;
            (function.file == caller.file && spans).then_some(enclosing.start_line)
        };
        let innermost = candidates.iter().filter_map(|&index| encloser(index)).max();
        let inside = candidates.iter().copied();
        inside
            .filter(|&index| innermost.is_some() && encloser(index) == innermost)
            .collect()
    }

    /// The candidates `admitted` that no body encloses, in the caller's file
    /// when there are any there, else in the other files.
    fn in_file_first(
        &self,
        caller: &Caller<'_>,
        candidates: &[usize],
        admitted: impl Fn(&Function<'_>) -> bool,
    ) -> Vec<usize> {
        let admitted = candidates.iter().copied().filter(|&index| {
            let function = &self.functions[index];
            function.enclosing.is_none() && admitted(function)
        });
        let (same_file, other_files): (Vec<_>, Vec<_>) =
            admitted.partition(|&index| self.functions[index].file == caller.file);
        if same_file.is_empty() {
            other_files
        } else {
            same_file
        }
    }
}

/// `checking` grown by every function whose `calls` reach a checking one,
/// until none is added.
fn spread(mut checking: Vec<bool>, calls: &[Vec<usize>]) -> Vec<bool> {
    let reaches = |checking: &[bool], index: usize| {
        !checking[index] && calls[index].iter().any(|&callee| checking[callee])
    };
    while let Some(newly) = (0..checking.len()).find(|&index| reaches(&checking, index)) {
        checking[newly] = true;
    }
    checking
}

/// Whether a call qualified by `qualifier`, or a glob of it, can name
/// `function`.
fn admits(qualifier: &str, function: &Function<'_>, caller: &Caller<'_>) -> bool {
    match qualifier {
        "self" | "super" | "crate" => !function.method,
        "Self" => function.method && caller.owner == Some(function.scope),
        _ => function.scope == qualifier,
    }
}

/// Every function of `facts`, with the function whose body declares it.
fn functions<'f>(facts: &[&'f FileFacts]) -> Vec<Function<'f>> {
    let mut functions = Vec::new();
    for (file, fact) in facts.iter().enumerate() {
        let first = functions.len();
        functions.extend(fact.items.functions.iter().map(|function| {
            let owner = owner(function);
            let scope = owner.unwrap_or(&function.module_key);
            Function {
                file,
                fact: function,
                scope: scope.rsplit("::").next().unwrap_or(scope),
                method: owner.is_some(),
                enclosing: None,
            }
        }));
        for index in first..functions.len() {
            functions[index].enclosing =
                enclosing(&functions[first..], functions[index].fact).map(|offset| first + offset);
        }
    }
    functions
}

/// The innermost of `functions` whose text strictly encloses `inner`'s.
fn enclosing(functions: &[Function<'_>], inner: &FunctionFact) -> Option<usize> {
    let encloses = |outer: &FunctionFact| {
        outer.start_line <= inner.start_line
            && inner.end_line <= outer.end_line
            && (outer.start_line, outer.end_line) != (inner.start_line, inner.end_line)
    };
    let enclosing = functions.iter().enumerate();
    let enclosing = enclosing.filter(|(_, outer)| encloses(outer.fact));
    enclosing
        .max_by_key(|(_, outer)| outer.fact.start_line)
        .map(|(index, _)| index)
}

/// The type a method belongs to: what its qualified name holds between its
/// module and its name.
fn owner(function: &FunctionFact) -> Option<&str> {
    let inner = function.qualified_name.strip_prefix(&function.module_key)?;
    let inner = inner.strip_prefix("::")?.strip_suffix(&function.name)?;
    inner.strip_suffix("::").filter(|owner| !owner.is_empty())
}

/// The last names of the modules `fact` glob-imports.
fn globs(fact: &FileFacts) -> Vec<&str> {
    let globs = fact.graph.dependencies.iter();
    let globs = globs.filter_map(|path| path.strip_suffix("::*"));
    globs
        .map(|path| path.rsplit("::").next().unwrap_or(path))
        .collect()
}

/// For each of `facts`, the files of every target that reaches it through
/// `mod` declarations, itself included.
fn targets(facts: &[&FileFacts], files: &HashMap<&str, usize>) -> Vec<BTreeSet<usize>> {
    let mounts = facts.iter().map(|fact| {
        let modules = fact.graph.module_files.iter();
        let modules = modules.filter_map(|module| files.get(module.path.as_str()).copied());
        modules.collect::<Vec<_>>()
    });
    let mounts = mounts.collect::<Vec<_>>();
    let mut targets = (0..facts.len())
        .map(|file| BTreeSet::from([file]))
        .collect::<Vec<_>>();
    let roots = facts
        .iter()
        .enumerate()
        .filter(|(_, fact)| fact.target_kind != "module");
    for (root, _) in roots {
        let reached = reached(root, &mounts);
        for &file in &reached {
            targets[file].extend(&reached);
        }
    }
    targets
}

/// `root` and the files its `mounts` reach.
fn reached(root: usize, mounts: &[Vec<usize>]) -> BTreeSet<usize> {
    let mut reached = BTreeSet::from([root]);
    let mut pending = vec![root];
    while let Some(file) = pending.pop() {
        pending.extend(
            mounts[file]
                .iter()
                .filter(|&&module| reached.insert(module)),
        );
    }
    reached
}
