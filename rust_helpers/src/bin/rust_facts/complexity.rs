//! Per-function complexity from syntax: branch and path pressure, nesting,
//! cyclomatic and cognitive complexity, and test-body assertions.
use super::syntax::path_to_string;
use syn::visit::{self, Visit};
use syn::{
    BinOp, ExprBinary, ExprBreak, ExprCall, ExprClosure, ExprContinue, ExprIf, ExprMatch, ExprTry,
};

#[derive(Default)]
pub(super) struct TestBodyQuality {
    pub(super) assertion_count: usize,
    pub(super) sut_call_count: usize,
}

pub(super) fn test_body_quality(body: &syn::Block) -> TestBodyQuality {
    let mut quality = TestBodyQuality::default();
    quality.visit_block(body);
    quality
}

impl<'ast> Visit<'ast> for TestBodyQuality {
    fn visit_macro(&mut self, item: &'ast syn::Macro) {
        let name = path_to_string(&item.path);
        if name.contains("assert") || name.contains("snapshot") {
            self.assertion_count += 1;
            self.sut_call_count += usize::from(item.tokens.to_string().contains('('));
        } else {
            self.sut_call_count += 1;
        }
        visit::visit_macro(self, item);
    }

    fn visit_expr_call(&mut self, expression: &'ast ExprCall) {
        self.sut_call_count += 1;
        if let syn::Expr::Path(path) = expression.func.as_ref()
            && path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident.to_string().starts_with("assert_"))
        {
            self.assertion_count += 1;
        }
        visit::visit_expr_call(self, expression);
    }

    fn visit_expr_method_call(&mut self, expression: &'ast syn::ExprMethodCall) {
        self.sut_call_count += 1;
        visit::visit_expr_method_call(self, expression);
    }
}

#[derive(Default)]
pub(super) struct FunctionComplexity {
    pub(super) branch_pressure: usize,
    pub(super) path_pressure: usize,
    pub(super) nesting_depth: usize,
    pub(super) max_nesting_depth: usize,
}

impl FunctionComplexity {
    fn enter_branch(&mut self, path_increment: usize) {
        self.branch_pressure += 1 + self.nesting_depth;
        self.path_pressure += path_increment;
        self.nesting_depth += 1;
        self.max_nesting_depth = self.max_nesting_depth.max(self.nesting_depth);
    }

    fn leave_branch(&mut self) {
        self.nesting_depth = self.nesting_depth.saturating_sub(1);
    }
}

impl<'ast> Visit<'ast> for FunctionComplexity {
    fn visit_expr(&mut self, expression: &'ast syn::Expr) {
        let pressure = match expression {
            syn::Expr::If(_) | syn::Expr::ForLoop(_) | syn::Expr::While(_) | syn::Expr::Loop(_) => {
                Some(1)
            }
            syn::Expr::Match(expr) => Some(expr.arms.len().saturating_sub(1).max(1)),
            _ => None,
        };
        if let Some(pressure) = pressure {
            self.enter_branch(pressure);
        }
        visit::visit_expr(self, expression);
        if pressure.is_some() {
            self.leave_branch();
        }
    }

    fn visit_expr_binary(&mut self, expression: &'ast ExprBinary) {
        if matches!(expression.op, BinOp::And(_) | BinOp::Or(_)) {
            self.branch_pressure += 1;
            self.path_pressure += 1;
        }
        visit::visit_expr_binary(self, expression);
    }

    fn visit_expr_try(&mut self, expression: &'ast ExprTry) {
        self.branch_pressure += 1;
        visit::visit_expr_try(self, expression);
    }
}

#[derive(Default)]
pub(super) struct StandardComplexity {
    pub(super) cyclomatic_complexity: usize,
    pub(super) cognitive_complexity: usize,
    pub(super) cognitive_nesting: usize,
    pub(super) logical_expression_depth: usize,
    pub(super) next_if_is_else_if: bool,
}

impl StandardComplexity {
    fn enter_cognitive_structure(&mut self) {
        self.cognitive_complexity += 1 + self.cognitive_nesting;
        self.cognitive_nesting += 1;
    }

    fn leave_cognitive_structure(&mut self) {
        self.cognitive_nesting = self.cognitive_nesting.saturating_sub(1);
    }

    fn logical_sequence_complexity(expression: &ExprBinary) -> usize {
        fn operators(expression: &syn::Expr, result: &mut Vec<bool>) {
            if let syn::Expr::Binary(binary) = expression
                && matches!(binary.op, BinOp::And(_) | BinOp::Or(_))
            {
                operators(&binary.left, result);
                result.push(matches!(binary.op, BinOp::And(_)));
                operators(&binary.right, result);
            }
        }

        let mut sequence = Vec::new();
        operators(&syn::Expr::Binary(expression.clone()), &mut sequence);
        sequence
            .windows(2)
            .filter(|pair| pair[0] != pair[1])
            .count()
            + usize::from(!sequence.is_empty())
    }
}

impl<'ast> Visit<'ast> for StandardComplexity {
    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if arm.guard.is_some() {
            self.cyclomatic_complexity += 1;
            self.cognitive_complexity += 1;
        }
        visit::visit_arm(self, arm);
    }

    fn visit_expr_if(&mut self, expression: &'ast ExprIf) {
        self.cyclomatic_complexity += 1;
        let is_else_if = std::mem::take(&mut self.next_if_is_else_if);
        if !is_else_if {
            self.enter_cognitive_structure();
        }

        self.visit_expr(&expression.cond);
        self.visit_block(&expression.then_branch);
        if let Some((_, alternative)) = &expression.else_branch {
            self.cognitive_complexity += 1;
            if matches!(alternative.as_ref(), syn::Expr::If(_)) {
                self.next_if_is_else_if = true;
            }
            self.visit_expr(alternative);
        }

        if !is_else_if {
            self.leave_cognitive_structure();
        }
    }

    fn visit_expr_match(&mut self, expression: &'ast ExprMatch) {
        self.cyclomatic_complexity += expression.arms.len();
        self.enter_cognitive_structure();
        visit::visit_expr_match(self, expression);
        self.leave_cognitive_structure();
    }

    fn visit_expr(&mut self, expression: &'ast syn::Expr) {
        let is_loop = matches!(
            expression,
            syn::Expr::ForLoop(_) | syn::Expr::While(_) | syn::Expr::Loop(_)
        );
        if is_loop {
            self.cyclomatic_complexity += 1;
            self.enter_cognitive_structure();
        }
        visit::visit_expr(self, expression);
        if is_loop {
            self.leave_cognitive_structure();
        }
    }

    fn visit_expr_binary(&mut self, expression: &'ast ExprBinary) {
        if matches!(expression.op, BinOp::And(_) | BinOp::Or(_)) {
            self.cyclomatic_complexity += 1;
            if self.logical_expression_depth == 0 {
                self.cognitive_complexity += Self::logical_sequence_complexity(expression);
            }
            self.logical_expression_depth += 1;
            visit::visit_expr_binary(self, expression);
            self.logical_expression_depth = self.logical_expression_depth.saturating_sub(1);
        } else {
            visit::visit_expr_binary(self, expression);
        }
    }

    fn visit_expr_try(&mut self, expression: &'ast ExprTry) {
        self.cyclomatic_complexity += 1;
        visit::visit_expr_try(self, expression);
    }

    fn visit_expr_closure(&mut self, expression: &'ast ExprClosure) {
        self.cognitive_nesting += 1;
        visit::visit_expr_closure(self, expression);
        self.cognitive_nesting = self.cognitive_nesting.saturating_sub(1);
    }

    fn visit_expr_break(&mut self, expression: &'ast ExprBreak) {
        self.cognitive_complexity += usize::from(expression.label.is_some());
        visit::visit_expr_break(self, expression);
    }

    fn visit_expr_continue(&mut self, expression: &'ast ExprContinue) {
        self.cognitive_complexity += usize::from(expression.label.is_some());
        visit::visit_expr_continue(self, expression);
    }
}
