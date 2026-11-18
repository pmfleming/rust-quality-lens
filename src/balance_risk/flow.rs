use super::{
    Pair,
    inventory::{location, receiver_name},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use syn::{Expr, Stmt, spanned::Spanned};

type Site = (usize, usize);
type Stack = Vec<Site>;
type Paths = BTreeSet<Stack>;
const PATH_LIMIT: usize = 128;
const DEPTH_LIMIT: usize = 128;

pub(super) fn analyze(pair: &Pair, block: &syn::Block, unsupported: Option<&str>) -> Value {
    let mut flow = Flow {
        pair,
        unknown: Vec::new(),
        findings: Vec::new(),
        seen: BTreeSet::new(),
        depth: 0,
    };
    if let Some(reason) = unsupported {
        flow.unsupported(block.span(), reason);
    } else {
        let paths = flow.block(block, BTreeSet::from([Vec::new()]));
        flow.exit(
            &paths,
            block.brace_token.span.close(),
            "function fallthrough",
        );
    }
    json!({"status":if !flow.unknown.is_empty() {"unknown"} else if flow.findings.is_empty() {"balanced-supported-paths"} else {"potential-imbalance"},
        "unknown_reasons":flow.unknown,"findings":flow.findings})
}

struct Flow<'a> {
    pair: &'a Pair,
    unknown: Vec<Value>,
    findings: Vec<Value>,
    seen: BTreeSet<String>,
    depth: usize,
}
impl Flow<'_> {
    fn unsupported(&mut self, span: proc_macro2::Span, reason: &str) -> Paths {
        let row = json!({"location":location(span),"reason":reason});
        if !self.unknown.contains(&row) {
            self.unknown.push(row);
        }
        Paths::new() // Do not invent a continuation after unknown effects.
    }

    /// The configured receiver's root binding (`self` in `self.lexical`).
    fn root(&self) -> &str {
        self.pair.receiver.split('.').next().unwrap_or("")
    }

    fn shadows(&self, pattern: &syn::Pat) -> bool {
        pattern_binds(pattern, self.root())
    }

    fn block(&mut self, block: &syn::Block, mut paths: Paths) -> Paths {
        for stmt in &block.stmts {
            if paths.is_empty() {
                break;
            }
            paths = self.statement(stmt, paths);
        }
        paths
    }

    fn statement(&mut self, stmt: &Stmt, paths: Paths) -> Paths {
        match stmt {
            Stmt::Expr(expr, _) => self.expr(expr, paths),
            Stmt::Local(local) => self.local(local, paths),
            Stmt::Item(_) => paths, // Declarations are not executed here.
            Stmt::Macro(mac) => {
                self.unsupported(mac.span(), "macro execution/expansion is not modeled")
            }
        }
    }

    fn local(&mut self, local: &syn::Local, paths: Paths) -> Paths {
        let paths = match &local.init {
            Some(init) => self.initializer(init, paths),
            None => paths,
        };
        // Rebinding a root can change receiver identity even without an alias expression.
        if self.shadows(&local.pat) {
            self.unsupported(local.span(), "configured receiver root is shadowed")
        } else {
            paths
        }
    }

    fn initializer(&mut self, init: &syn::LocalInit, paths: Paths) -> Paths {
        let paths = self.expr(&init.expr, paths);
        if let Some((_, otherwise)) = &init.diverge
            && !self.expr(otherwise, paths.clone()).is_empty()
        {
            self.unsupported(
                otherwise.span(),
                "let-else branch did not have a supported diverging exit",
            );
        }
        paths
    }

    fn expr(&mut self, expr: &Expr, paths: Paths) -> Paths {
        if paths.is_empty() {
            return paths;
        }
        if self.depth >= DEPTH_LIMIT || paths.len() > PATH_LIMIT {
            return self.unsupported(expr.span(), "control-flow analysis budget exceeded");
        }
        self.depth += 1;
        let result = self.expression(expr, paths);
        self.depth -= 1;
        if result.len() > PATH_LIMIT {
            self.unsupported(expr.span(), "control-flow path budget exceeded")
        } else {
            result
        }
    }

    fn expression(&mut self, expr: &Expr, paths: Paths) -> Paths {
        if let Some(inner) = wrapped(expr) {
            return self.expr(inner, paths);
        }
        match expr {
            Expr::Return(_) | Expr::Try(_) | Expr::If(_) | Expr::Match(_) | Expr::Binary(_) => {
                self.control(expr, paths)
            }
            Expr::Let(_) | Expr::Field(_) | Expr::Path(_) | Expr::Lit(_) => {
                self.binding(expr, paths)
            }
            Expr::Block(block) if block.label.is_none() => self.block(&block.block, paths),
            Expr::Unsafe(block) => self.block(&block.block, paths),
            _ => self.operands(expr, paths),
        }
    }

    /// Exits and branches: where paths end, fork or rejoin.
    fn control(&mut self, expr: &Expr, paths: Paths) -> Paths {
        match expr {
            Expr::Return(ret) => {
                let paths = ret
                    .expr
                    .as_ref()
                    .map_or(paths.clone(), |expr| self.expr(expr, paths));
                self.exit(&paths, ret.return_token.span, "return");
                Paths::new()
            }
            Expr::Try(attempt) => {
                let paths = self.expr(&attempt.expr, paths);
                self.exit(&paths, attempt.question_token.span, "? error/None return");
                paths // Success also continues.
            }
            Expr::If(branch) => {
                let paths = self.expr(&branch.cond, paths);
                let mut result = self.block(&branch.then_branch, paths.clone());
                result.extend(
                    branch
                        .else_branch
                        .as_ref()
                        .map_or(paths.clone(), |(_, expr)| self.expr(expr, paths)),
                );
                result
            }
            Expr::Match(branch) => self.match_expr(branch, paths),
            Expr::Binary(binary) => {
                let left = self.expr(&binary.left, paths);
                let mut right = self.expr(&binary.right, left.clone());
                // Short-circuiting operators may skip the right operand.
                if matches!(binary.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) {
                    right.extend(left);
                }
                right
            }
            _ => unreachable!("not a control-flow expression"),
        }
    }

    /// Names and patterns: where the receiver may be aliased or shadowed.
    fn binding(&mut self, expr: &Expr, paths: Paths) -> Paths {
        match expr {
            Expr::Let(binding) if self.shadows(&binding.pat) => self.unsupported(
                expr.span(),
                "configured receiver root is shadowed by a pattern",
            ),
            Expr::Let(binding) => self.expr(&binding.expr, paths),
            _ if receiver_name(expr).is_some_and(|name| self.touches(&name)) => self.unsupported(
                expr.span(),
                "receiver or its owner escapes the configured pair (alias, replacement or opaque call)",
            ),
            // Named unrelated fields are inert; computed bases may have effects.
            Expr::Field(field) if receiver_name(expr).is_none() => self.expr(&field.base, paths),
            _ => paths,
        }
    }

    /// Calls and compound values: operands evaluated left to right.
    fn operands(&mut self, expr: &Expr, paths: Paths) -> Paths {
        match expr {
            Expr::MethodCall(call) => self.method(call, paths),
            Expr::Call(call) => {
                let paths = self.expr(&call.func, paths);
                self.sequence(call.args.iter(), paths)
            }
            Expr::Tuple(tuple) => self.sequence(tuple.elems.iter(), paths),
            Expr::Array(array) => self.sequence(array.elems.iter(), paths),
            Expr::Index(index) => self.sequence([&*index.expr, &*index.index].into_iter(), paths),
            Expr::Assign(assign) => {
                self.sequence([&*assign.right, &*assign.left].into_iter(), paths)
            }
            Expr::Struct(record) => {
                let paths = self.sequence(record.fields.iter().map(|field| &field.expr), paths);
                record.rest.as_ref().map_or(paths.clone(), |rest| self.expr(rest, paths))
            }
            _ => self.unsupported(
                expr.span(),
                "unsupported control flow or deferred/opaque execution (loop, break/continue, closure, async, macro, etc.)",
            ),
        }
    }

    fn match_expr(&mut self, branch: &syn::ExprMatch, paths: Paths) -> Paths {
        let paths = self.expr(&branch.expr, paths);
        if branch
            .arms
            .iter()
            .any(|arm| arm.guard.is_some() || self.shadows(&arm.pat))
        {
            return self.unsupported(
                branch.span(),
                "match guards or receiver-shadowing patterns are not modeled",
            );
        }
        let mut result = Paths::new();
        for arm in &branch.arms {
            result.extend(self.expr(&arm.body, paths.clone()));
            if result.len() > PATH_LIMIT {
                return self.unsupported(branch.span(), "control-flow path budget exceeded");
            }
        }
        result
    }

    fn sequence<'a>(&mut self, exprs: impl Iterator<Item = &'a Expr>, mut paths: Paths) -> Paths {
        for expr in exprs {
            paths = self.expr(expr, paths);
        }
        paths
    }

    fn touches(&self, name: &str) -> bool {
        name == self.pair.receiver
            || self.pair.receiver.starts_with(&format!("{name}."))
            || name.starts_with(&format!("{}.", self.pair.receiver))
    }

    fn method(&mut self, call: &syn::ExprMethodCall, paths: Paths) -> Paths {
        let selected = receiver_name(&call.receiver).as_deref() == Some(&self.pair.receiver);
        if !selected || (call.method != self.pair.enter && call.method != self.pair.leave) {
            let paths = self.expr(&call.receiver, paths);
            return self.sequence(call.args.iter(), paths);
        }
        let paths = self.sequence(call.args.iter(), paths);
        if call.method == self.pair.enter {
            self.enter(call, paths)
        } else {
            self.leave(call, paths)
        }
    }

    /// Pushes this entry site onto every path's open-entry stack.
    fn enter(&mut self, call: &syn::ExprMethodCall, paths: Paths) -> Paths {
        if paths.iter().any(|stack| stack.len() >= DEPTH_LIMIT) {
            return self.unsupported(call.span(), "protocol nesting budget exceeded");
        }
        let at = call.method.span().start();
        paths
            .into_iter()
            .map(|mut stack| {
                stack.push((at.line, at.column + 1));
                stack
            })
            .collect()
    }

    /// Pops the innermost open entry on every path; a path with none is a finding.
    fn leave(&mut self, call: &syn::ExprMethodCall, paths: Paths) -> Paths {
        let mut result = Paths::new();
        for mut stack in paths {
            if stack.pop().is_none() {
                self.finding(
                    call.method.span(),
                    "leave-without-entry",
                    &[],
                    "leave reached without an entry in this function",
                );
            }
            result.insert(stack);
        }
        result
    }

    fn exit(&mut self, paths: &Paths, span: proc_macro2::Span, reason: &str) {
        for stack in paths.iter().filter(|stack| !stack.is_empty()) {
            self.finding(span, "entry-without-leave", stack, reason);
        }
    }

    fn finding(&mut self, span: proc_macro2::Span, kind: &str, stack: &[Site], reason: &str) {
        // One location/kind per function, retaining a representative unmatched stack.
        // This counts suspect exit locations, not the number of feasible paths.
        let key = format!("{kind}:{}:{}", span.start().line, span.start().column);
        if self.seen.insert(key) {
            self.findings.push(json!({"rule_id":"rust.balance.potential-imbalance","severity":"warning","status":"potential",
                "pair_id":self.pair.id,"path":self.pair.path,"line":span.start().line,"column":span.start().column+1,
                "kind":kind,"unmatched_entries":stack.iter().map(|(line,column)| json!({"line":line,"column":column})).collect::<Vec<_>>(),
                "message":format!("{}: {reason}; potential manual protocol imbalance, not proven runtime failure", self.pair.id)}));
        }
    }
}

/// The operand of a transparent wrapper (parentheses, group, unary, borrow, cast).
fn wrapped(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::Paren(inner) => Some(&inner.expr),
        Expr::Group(inner) => Some(&inner.expr),
        Expr::Unary(inner) => Some(&inner.expr),
        Expr::Reference(inner) => Some(&inner.expr),
        Expr::Cast(inner) => Some(&inner.expr),
        _ => None,
    }
}

fn pattern_binds(pattern: &syn::Pat, name: &str) -> bool {
    use syn::visit::Visit;
    struct Bindings<'a> {
        name: &'a str,
        found: bool,
    }
    impl<'ast> Visit<'ast> for Bindings<'_> {
        fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
            self.found |= pat.ident == self.name;
            syn::visit::visit_pat_ident(self, pat);
        }
    }
    let mut bindings = Bindings { name, found: false };
    bindings.visit_pat(pattern);
    bindings.found
}
