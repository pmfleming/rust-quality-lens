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

    fn block(&mut self, block: &syn::Block, mut paths: Paths) -> Paths {
        for stmt in &block.stmts {
            if paths.is_empty() {
                break;
            }
            paths = match stmt {
                Stmt::Expr(expr, _) => self.expr(expr, paths),
                Stmt::Local(local) => {
                    if let Some(init) = &local.init {
                        let paths = self.expr(&init.expr, paths);
                        if let Some((_, otherwise)) = &init.diverge {
                            let diverging = self.expr(otherwise, paths.clone());
                            if !diverging.is_empty() {
                                self.unsupported(
                                    otherwise.span(),
                                    "let-else branch did not have a supported diverging exit",
                                );
                            }
                        }
                        // Rebinding a root can change receiver identity even without an alias expression.
                        if pattern_binds(
                            &local.pat,
                            self.pair.receiver.split('.').next().unwrap_or(""),
                        ) {
                            self.unsupported(local.span(), "configured receiver root is shadowed")
                        } else {
                            paths
                        }
                    } else if pattern_binds(
                        &local.pat,
                        self.pair.receiver.split('.').next().unwrap_or(""),
                    ) {
                        self.unsupported(local.span(), "configured receiver root is shadowed")
                    } else {
                        paths
                    }
                }
                Stmt::Item(_) => paths, // Declarations are not executed here.
                Stmt::Macro(mac) => {
                    self.unsupported(mac.span(), "macro execution/expansion is not modeled")
                }
            };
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
        match expr {
            Expr::MethodCall(call) => self.method(call, paths),
            Expr::Call(call) => {
                let paths = self.expr(&call.func, paths);
                self.sequence(call.args.iter(), paths)
            }
            Expr::Return(ret) => {
                let paths = ret.expr.as_ref().map_or(paths.clone(), |expr| self.expr(expr, paths));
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
                result.extend(branch.else_branch.as_ref().map_or(paths.clone(), |(_, expr)| self.expr(expr, paths)));
                result
            }
            Expr::Match(branch) => self.match_expr(branch, paths),
            Expr::Block(block) if block.label.is_none() => self.block(&block.block, paths),
            Expr::Unsafe(block) => self.block(&block.block, paths),
            Expr::Paren(paren) => self.expr(&paren.expr, paths),
            Expr::Group(group) => self.expr(&group.expr, paths),
            Expr::Binary(binary) => {
                let left = self.expr(&binary.left, paths);
                let mut right = self.expr(&binary.right, left.clone());
                if matches!(binary.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) { right.extend(left); }
                right
            }
            Expr::Unary(unary) => self.expr(&unary.expr, paths),
            Expr::Reference(reference) => self.expr(&reference.expr, paths),
            Expr::Cast(cast) => self.expr(&cast.expr, paths),
            Expr::Tuple(tuple) => self.sequence(tuple.elems.iter(), paths),
            Expr::Array(array) => self.sequence(array.elems.iter(), paths),
            Expr::Index(index) => {
                let paths = self.expr(&index.expr, paths);
                self.expr(&index.index, paths)
            }
            Expr::Struct(record) => {
                let paths = self.sequence(record.fields.iter().map(|field| &field.expr), paths);
                record.rest.as_ref().map_or(paths.clone(), |rest| self.expr(rest, paths))
            }
            Expr::Assign(assign) => {
                let paths = self.expr(&assign.right, paths);
                self.expr(&assign.left, paths)
            }
            Expr::Let(binding) => {
                if pattern_binds(&binding.pat, self.pair.receiver.split('.').next().unwrap_or("")) {
                    self.unsupported(expr.span(), "configured receiver root is shadowed by a pattern")
                } else { self.expr(&binding.expr, paths) }
            }
            Expr::Field(_) | Expr::Path(_) => {
                if receiver_name(expr).is_some_and(|name| self.touches(&name)) {
                    self.unsupported(expr.span(), "receiver or its owner escapes the configured pair (alias, replacement or opaque call)")
                } else if let Expr::Field(field) = expr {
                    // Named unrelated fields are inert; computed bases may have effects.
                    if receiver_name(expr).is_some() { paths } else { self.expr(&field.base, paths) }
                } else { paths }
            }
            Expr::Lit(_) => paths,
            _ => self.unsupported(expr.span(), "unsupported control flow or deferred/opaque execution (loop, break/continue, closure, async, macro, etc.)"),
        }
    }

    fn match_expr(&mut self, branch: &syn::ExprMatch, paths: Paths) -> Paths {
        let paths = self.expr(&branch.expr, paths);
        let root = self.pair.receiver.split('.').next().unwrap_or("");
        if branch
            .arms
            .iter()
            .any(|arm| arm.guard.is_some() || pattern_binds(&arm.pat, root))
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
        let name = receiver_name(&call.receiver);
        let selected = name.as_deref() == Some(&self.pair.receiver);
        if selected && (call.method == self.pair.enter || call.method == self.pair.leave) {
            let paths = self.sequence(call.args.iter(), paths);
            let at = call.method.span().start();
            let mut result = Paths::new();
            for mut stack in paths {
                if call.method == self.pair.enter {
                    if stack.len() >= DEPTH_LIMIT {
                        return self.unsupported(call.span(), "protocol nesting budget exceeded");
                    }
                    stack.push((at.line, at.column + 1));
                } else if stack.pop().is_none() {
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
        } else {
            let paths = self.expr(&call.receiver, paths);
            self.sequence(call.args.iter(), paths)
        }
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
