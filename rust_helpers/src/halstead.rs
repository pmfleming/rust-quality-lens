//! Versioned syntax-token Halstead measurements. See docs/halstead.md.

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use quote::ToTokens;
use serde::Serialize;
use std::collections::BTreeSet;

/// Number of distinct operator identities (`n1`), not operator occurrences.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct DistinctOperators(usize);

impl DistinctOperators {
    /// Returns the raw count for explicit numerical calculations.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Number of operator occurrences (`N1`), not distinct identities.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct TotalOperators(usize);

impl TotalOperators {
    /// Returns the raw count for explicit numerical calculations.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Number of distinct operand identities (`n2`), not operand occurrences.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct DistinctOperands(usize);

impl DistinctOperands {
    /// Returns the raw count for explicit numerical calculations.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Number of operand occurrences (`N2`), not distinct identities.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct TotalOperands(usize);

impl TotalOperands {
    /// Returns the raw count for explicit numerical calculations.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Combined distinct operator and operand count (`n1 + n2`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Vocabulary(usize);

impl Vocabulary {
    /// Returns the raw count for explicit numerical calculations.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Combined operator and operand occurrence count (`N1 + N2`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Length(usize);

impl Length {
    /// Returns the raw count for explicit numerical calculations.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Halstead volume (`length * log2(vocabulary)`), zero for empty vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Volume(f64);

impl Volume {
    /// Returns the unrounded calculated value.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

/// Defined Halstead difficulty; absence is represented by `Option<Difficulty>`.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Difficulty(f64);

impl Difficulty {
    /// Returns the unrounded calculated value.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

/// Halstead effort (`difficulty * volume`), not time or measured human work.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct Effort(f64);

impl Effort {
    /// Returns the unrounded calculated value.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

/// Syntax-token measurements for one scope under the versioned Halstead model.
///
/// Quantities have distinct types and serialize as ordinary JSON numbers. Use
/// their `get()` methods when explicit raw arithmetic is needed. These types
/// prevent category substitution, not inconsistent combinations of measurements.
///
/// Operator counts cannot be substituted for operand counts:
/// ```compile_fail,E0308
/// use rust_quality_lens_helpers::halstead::{DistinctOperands, DistinctOperators};
/// fn confuse(value: DistinctOperators) -> DistinctOperands { value }
/// ```
/// Distinct counts cannot be substituted for occurrence counts:
/// ```compile_fail,E0308
/// use rust_quality_lens_helpers::halstead::{DistinctOperators, TotalOperators};
/// fn confuse(value: DistinctOperators) -> TotalOperators { value }
/// ```
/// Derived quantities are not interchangeable either:
/// ```compile_fail,E0308
/// use rust_quality_lens_helpers::halstead::{Difficulty, Effort};
/// fn confuse(value: Difficulty) -> Effort { value }
/// ```
#[derive(Clone, Debug, Serialize)]
pub struct HalsteadMetrics {
    /// Number of distinct operator identities (`n1`).
    pub distinct_operators: DistinctOperators,
    /// Number of operator occurrences (`N1`).
    pub total_operators: TotalOperators,
    /// Number of distinct operand identities (`n2`).
    pub distinct_operands: DistinctOperands,
    /// Number of operand occurrences (`N2`).
    pub total_operands: TotalOperands,
    /// Sum of distinct operators and operands (`n1 + n2`).
    pub vocabulary: Vocabulary,
    /// Sum of operator and operand occurrences (`N1 + N2`).
    pub length: Length,
    /// Token length times log2 vocabulary; zero for an empty vocabulary.
    pub volume: Volume,
    /// `(n1 / 2) * (N2 / n2)`; zero for empty scopes, unknown without operands.
    pub difficulty: Option<Difficulty>,
    /// Difficulty times volume, unknown when difficulty is undefined.
    pub effort: Option<Effort>,
}

#[derive(Default)]
struct Counts {
    operators: BTreeSet<String>,
    operands: BTreeSet<String>,
    total_operators: TotalOperators,
    total_operands: TotalOperands,
}

/// Measures one scope directly, retaining distinct identities until finalization.
/// Input is syn's syntax-token stream, not formatted text or a LOC proxy.
pub fn measure(syntax: &impl ToTokens) -> HalsteadMetrics {
    let mut counts = Counts::default();
    counts.scan(syntax.to_token_stream());
    counts.finish()
}

impl Counts {
    fn operator(&mut self, value: impl Into<String>) {
        self.operators.insert(value.into());
        self.total_operators.0 += 1;
    }

    fn operand(&mut self, category: &str, value: impl std::fmt::Display) {
        self.operands.insert(format!("{category}:{value}"));
        self.total_operands.0 += 1;
    }

    fn scan(&mut self, stream: TokenStream) {
        let tokens = stream.into_iter().collect::<Vec<_>>();
        let mut remaining = tokens.as_slice();
        while !remaining.is_empty() {
            let consumed =
                attribute_end(remaining, 0).unwrap_or_else(|| self.scan_token(remaining));
            remaining = &remaining[consumed..];
        }
    }

    // Called only with the nonempty remainder of a token stream.
    fn scan_token(&mut self, tokens: &[TokenTree]) -> usize {
        match &tokens[0] {
            TokenTree::Group(group) => {
                match group.delimiter() {
                    Delimiter::Parenthesis => self.operator("()"),
                    Delimiter::Brace => self.operator("{}"),
                    Delimiter::Bracket => self.operator("[]"),
                    Delimiter::None => {}
                }
                self.scan(group.stream());
            }
            TokenTree::Ident(ident) => {
                let spelling = ident.to_string();
                if is_keyword_operator(&spelling) {
                    self.operator(spelling);
                } else {
                    self.operand("ident", spelling);
                }
            }
            TokenTree::Literal(literal) => self.operand("literal", literal),
            TokenTree::Punct(punct) => {
                if punct.as_char() == '\''
                    && punct.spacing() == Spacing::Joint
                    && let Some(TokenTree::Ident(lifetime)) = tokens.get(1)
                {
                    self.operand("lifetime", lifetime);
                    return 2;
                }
                let (operator, consumed) = punctuation(tokens);
                self.operator(operator);
                return consumed;
            }
        }
        1
    }

    fn finish(self) -> HalsteadMetrics {
        let distinct_operators = DistinctOperators(self.operators.len());
        let distinct_operands = DistinctOperands(self.operands.len());
        let vocabulary = Vocabulary(distinct_operators.get() + distinct_operands.get());
        let length = Length(self.total_operators.get() + self.total_operands.get());
        let volume = Volume(if vocabulary.get() == 0 {
            0.0
        } else {
            length.get() as f64 * (vocabulary.get() as f64).log2()
        });
        // D is undefined for a nonempty scope with no operands. The empty
        // scope has zero effort by explicit convention, not by dividing 0/0.
        let difficulty = if length.get() == 0 {
            Some(Difficulty(0.0))
        } else if distinct_operands.get() == 0 {
            None
        } else {
            Some(Difficulty(
                distinct_operators.get() as f64 / 2.0 * self.total_operands.get() as f64
                    / distinct_operands.get() as f64,
            ))
        };
        HalsteadMetrics {
            distinct_operators,
            total_operators: self.total_operators,
            distinct_operands,
            total_operands: self.total_operands,
            vocabulary,
            length,
            volume,
            difficulty,
            effort: difficulty.map(|difficulty| Effort(difficulty.get() * volume.get())),
        }
    }
}

fn attribute_end(tokens: &[TokenTree], start: usize) -> Option<usize> {
    if !matches!(&tokens[start], TokenTree::Punct(punct) if punct.as_char() == '#') {
        return None;
    }
    let mut next = start + 1;
    if matches!(tokens.get(next), Some(TokenTree::Punct(punct)) if punct.as_char() == '!') {
        next += 1;
    }
    matches!(tokens.get(next), Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Bracket)
        .then_some(next + 1)
}

fn punctuation(tokens: &[TokenTree]) -> (String, usize) {
    let mut spelling = String::new();
    let mut selected = (String::new(), 0);
    for (index, token) in tokens.iter().take(3).enumerate() {
        let TokenTree::Punct(punct) = token else {
            break;
        };
        spelling.push(punct.as_char());
        if index == 0 || is_compound_operator(&spelling) {
            selected = (spelling.clone(), index + 1);
        }
        if punct.spacing() != Spacing::Joint {
            break;
        }
    }
    selected
}

fn is_compound_operator(value: &str) -> bool {
    matches!(
        value,
        "+=" | "-="
            | "*="
            | "/="
            | "%="
            | "^="
            | "&="
            | "|="
            | "<<="
            | ">>="
            | "=="
            | "!="
            | "<="
            | ">="
            | "&&"
            | "||"
            | "<<"
            | ">>"
            | "::"
            | "->"
            | "=>"
            | ".."
            | "..="
            | "..."
    )
}

fn is_keyword_operator(value: &str) -> bool {
    // self/Self, booleans, primitive type names and raw identifiers are operands.
    // Include reserved keywords for opaque macro input, without expanding it.
    matches!(
        value,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "gen"
            | "macro"
            | "override"
            | "priv"
            | "try"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
    )
}

#[cfg(test)]
mod tests {
    use super::{HalsteadMetrics, measure};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn file(source: &str) -> syn::Result<HalsteadMetrics> {
        syn::parse_file(source).map(|file| measure(&file))
    }

    fn assert_counts(metrics: &HalsteadMetrics, counts: [usize; 4]) {
        assert_eq!(
            [
                metrics.distinct_operators.get(),
                metrics.total_operators.get(),
                metrics.distinct_operands.get(),
                metrics.total_operands.get(),
            ],
            counts
        );
    }

    #[test]
    fn matches_published_mozilla_rust_example() -> TestResult {
        // Independently tabulated in rust-code-analysis's Rust Halstead test.
        let metrics = file(
            r#"fn main() {
            let a = 5; let b = 5; let c = 5;
            let avg = (a + b + c) / 3;
            println!("{}", avg);
        }"#,
        )?;
        assert_counts(&metrics, [10, 23, 9, 15]);
        assert_eq!(metrics.vocabulary.get(), 19);
        assert_eq!(metrics.length.get(), 38);
        assert!((metrics.volume.get() - 161.42124551085624).abs() < 1e-10);
        assert!(
            metrics
                .difficulty
                .is_some_and(|value| (value.get() - 8.333333333333334).abs() < 1e-10)
        );
        assert!(
            metrics
                .effort
                .is_some_and(|value| (value.get() - 1345.177045923802).abs() < 1e-10)
        );
        Ok(())
    }

    #[test]
    fn hand_counted_repeated_operands_and_operators() -> TestResult {
        // Operators: fn, (), :, ->, {}, +, +; operands: f, x, i32, i32, x, x, 1.
        let metrics = file("fn f(x: i32) -> i32 { x + x + 1 }")?;
        assert_counts(&metrics, [6, 7, 4, 7]);
        assert_eq!(metrics.difficulty.map(super::Difficulty::get), Some(5.25));
        assert_eq!(
            metrics.effort.map(super::Effort::get),
            Some(5.25 * 14.0 * 10_f64.log2())
        );
        assert_eq!(
            serde_json::to_value(&metrics)?,
            serde_json::json!({
                "distinct_operators": 6, "total_operators": 7,
                "distinct_operands": 4, "total_operands": 7,
                "vocabulary": 10, "length": 14,
                "volume": 14.0 * 10_f64.log2(),
                "difficulty": 5.25, "effort": 5.25 * 14.0 * 10_f64.log2()
            })
        );
        Ok(())
    }

    #[test]
    fn ignores_layout_comments_and_attributes_not_literal_contents() -> TestResult {
        let plain = file("fn f() { let x = 1; x + x; }")?;
        let decorated = file(
            "#![allow(unused)]\n/// doc operators + -\n#[inline]\nfn f ( ) { /* x */ let x=1; // hello\nx + x; }",
        )?;
        assert_eq!(
            serde_json::to_value(plain)?,
            serde_json::to_value(decorated)?
        );
        let literals =
            file(r##"fn f() { ("+ // fn", r#"+ // fn"#, b"+ // fn", 'x', b'x', 1u8, 1); }"##)?;
        assert_counts(&literals, [5, 11, 8, 8]);
        Ok(())
    }

    #[test]
    fn handles_compound_operators_generics_lifetimes_and_raw_identifiers() -> TestResult {
        let syntax: syn::Expr = syn::parse_str("a >>= 1")?;
        assert_counts(&measure(&syntax), [1, 1, 2, 2]);
        let syntax: syn::Expr = syn::parse_str("a && b || a != b")?;
        assert_counts(&measure(&syntax), [3, 3, 2, 4]);
        let ty: syn::Type = syn::parse_str("Vec<Vec<&'a r#type>>")?;
        // Generic closing angles are separate syntax tokens, not a shift.
        assert_counts(&measure(&ty), [3, 5, 3, 4]);
        let reference: syn::Expr = syn::parse_str("&&x")?;
        assert_counts(&measure(&reference), [1, 2, 1, 1]);
        Ok(())
    }

    #[test]
    fn rust_expression_taxonomy_has_hand_counted_cases() -> TestResult {
        for (source, expected) in [
            ("f(x, x)", [2, 2, 2, 3]),
            ("xs[i]?", [2, 2, 2, 2]),
            ("x.method(y).field", [2, 3, 4, 4]),
            ("if ok { a } else { b }", [3, 4, 3, 3]),
            ("|x| x + 1", [2, 3, 2, 3]),
            ("move || true", [2, 3, 1, 1]),
            ("a..=b", [1, 1, 2, 2]),
            ("&raw const x", [2, 2, 2, 2]),
            ("'label: loop { break 'label; }", [5, 5, 1, 2]),
            ("vec![x, x + 1]", [4, 4, 3, 4]),
            ("δ + δ", [1, 1, 1, 2]),
            ("true && false", [1, 1, 2, 2]),
            ("pair.0", [1, 1, 2, 2]),
            ("-1 + 1u8 + 0x1", [2, 3, 3, 3]),
        ] {
            let syntax: syn::Expr = syn::parse_str(source)?;
            assert_counts(&measure(&syntax), expected);
        }
        assert_counts(&file("const X: i32 = 1;")?, [4, 4, 3, 3]);
        Ok(())
    }

    #[test]
    fn zero_and_undefined_cases_are_explicit_and_json_safe() -> TestResult {
        let empty = file("// no program")?;
        assert_counts(&empty, [0, 0, 0, 0]);
        assert_eq!(empty.effort.map(super::Effort::get), Some(0.0));
        let operators = measure(&syn::parse_str::<syn::Expr>("{}")?);
        assert_counts(&operators, [1, 1, 0, 0]);
        assert_eq!(operators.volume.get(), 0.0);
        assert_eq!(operators.difficulty, None);
        assert_eq!(operators.effort, None);
        assert_eq!(
            serde_json::to_value(operators)?["effort"],
            serde_json::Value::Null
        );
        let operand = measure(&syn::parse_str::<syn::Expr>("42")?);
        assert_eq!(operand.effort.map(super::Effort::get), Some(0.0));
        Ok(())
    }

    #[test]
    fn whole_file_counts_union_vocabulary_and_do_not_sum_effort() -> TestResult {
        let one = file("fn a() { 1 }")?;
        let two = file("fn b() { 1 }")?;
        let combined = file("fn a() { 1 } fn b() { 1 }")?;
        assert_counts(&combined, [3, 6, 3, 4]);
        assert_eq!(
            combined.total_operators.get(),
            one.total_operators.get() + two.total_operators.get()
        );
        assert_ne!(
            combined.distinct_operators.get(),
            one.distinct_operators.get() + two.distinct_operators.get()
        );
        assert_ne!(
            combined.effort.map(super::Effort::get),
            one.effort.zip(two.effort).map(|(a, b)| a.get() + b.get())
        );
        Ok(())
    }
}
