use clap::ValueEnum;

/// Standard measurement producers exposed by the CLI and artifact contracts.
#[derive(Clone, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum MeasureTool {
    /// The standard set: every tool except correctness, balance-risk,
    /// source-expansion, practices and practices-slow.
    All,
    /// Every tool of `all` except those that execute the project's tests
    /// (coverage and correctness-run).
    Static,
    Hotspots,
    Clones,
    #[value(name = "escape-hatches")]
    EscapeHatches,
    #[value(name = "type-health")]
    TypeHealth,
    Reliability,
    /// Opt-in configured manual entry/exit protocol review signal.
    #[value(name = "balance-risk")]
    BalanceRisk,
    #[value(name = "test-quality")]
    TestQuality,
    #[value(name = "architecture-rules")]
    ArchitectureRules,
    #[value(name = "api-health")]
    ApiHealth,
    #[value(name = "semantic-api")]
    SemanticApi,
    /// Opt-in expansion observations; deliberately not part of measure all.
    #[value(name = "source-expansion")]
    SourceExpansion,
    Correctness,
    #[value(name = "correctness-run")]
    CorrectnessRun,
    Locality,
    Leverage,
    #[value(name = "module-cohesion")]
    ModuleCohesion,
    Map,
    Coverage,
    #[value(name = "function-risk")]
    FunctionRisk,
    Practices,
    /// Periodic, expensive practice checks: mutation, repeated runs, Miri, fuzz, sanitizers.
    #[value(name = "practices-slow")]
    SlowPractices,
}

impl MeasureTool {
    pub(crate) fn all_tools() -> Vec<Self> {
        vec![
            Self::Hotspots,
            Self::Clones,
            Self::EscapeHatches,
            Self::Reliability,
            Self::ArchitectureRules,
            Self::ApiHealth,
            Self::SemanticApi,
            Self::TypeHealth,
            Self::Coverage,
            Self::FunctionRisk,
            Self::CorrectnessRun,
            Self::TestQuality,
            Self::Locality,
            Self::Leverage,
            Self::ModuleCohesion,
            Self::Map,
        ]
    }

    /// The tools `requested` names, each once, in the order `all` measures
    /// them whatever order they were given in; `all` and `static` stand for
    /// the tools they include. Tools outside `all` follow it, except the
    /// static correctness inventory, which precedes the test run as map
    /// reads either.
    pub(crate) fn selection(requested: &[Self]) -> Vec<Self> {
        let mut order = Self::all_tools();
        let run = order.iter().position(|tool| *tool == Self::CorrectnessRun);
        order.insert(run.unwrap_or(order.len()), Self::Correctness);
        order.extend([
            Self::Practices,
            Self::SlowPractices,
            Self::BalanceRisk,
            Self::SourceExpansion,
        ]);
        order.retain(|tool| requested.iter().any(|name| name.includes(tool)));
        order
    }

    /// Whether naming `self` selects `tool`.
    fn includes(&self, tool: &Self) -> bool {
        match self {
            Self::All => Self::all_tools().contains(tool),
            Self::Static => {
                Self::all_tools().contains(tool)
                    && !matches!(tool, Self::Coverage | Self::CorrectnessRun)
            }
            _ => self == tool,
        }
    }

    pub(crate) fn schema_tools() -> Vec<Self> {
        let mut tools = Self::all_tools();
        tools.push(Self::Practices);
        tools.push(Self::SlowPractices);
        tools.push(Self::BalanceRisk);
        tools.push(Self::SourceExpansion);
        tools
    }

    /// The tool that evaluates a practice rule: slow-tier rules (`verify --slow`)
    /// belong to `practices-slow`, every other practice rule to `practices`.
    pub(crate) fn for_practice_rule(rule: &str) -> Self {
        let slow = matches!(
            rule,
            "rust.tests.mutation"
                | "rust.tests.flaky-repeat"
                | "rust.safety.miri"
                | "rust.safety.fuzz"
        ) || rule.starts_with("rust.safety.sanitizer");
        if slow {
            Self::SlowPractices
        } else {
            Self::Practices
        }
    }

    pub(crate) fn requires_source_facts(&self) -> bool {
        !matches!(
            self,
            Self::All
                | Self::Static
                | Self::Practices
                | Self::SlowPractices
                | Self::SemanticApi
                | Self::BalanceRisk
        )
    }

    pub(crate) fn requires_correctness_facts(&self) -> bool {
        matches!(
            self,
            Self::Clones | Self::TestQuality | Self::Correctness | Self::CorrectnessRun
        )
    }

    pub(crate) fn requires_semantic_identity(&self) -> bool {
        matches!(
            self,
            Self::ArchitectureRules
                | Self::Locality
                | Self::Leverage
                | Self::ModuleCohesion
                | Self::Map
        )
    }

    pub(crate) fn name(&self) -> String {
        // Use the CLI vocabulary rather than maintaining a second name table.
        self.to_possible_value()
            .map_or_else(|| format!("{self:?}"), |value| value.get_name().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::MeasureTool::{
        self, All, Correctness, CorrectnessRun, Coverage, FunctionRisk, Hotspots, Leverage,
        Locality, Map, Practices, Static,
    };

    #[test]
    fn selections_follow_the_order_of_all_once_each() {
        assert_eq!(MeasureTool::selection(&[All]), MeasureTool::all_tools());
        assert_eq!(MeasureTool::selection(&[Hotspots]), [Hotspots]);
        assert_eq!(
            MeasureTool::selection(&[Map, Locality, Leverage, Locality]),
            [Locality, Leverage, Map]
        );
        assert_eq!(
            MeasureTool::selection(&[Practices, Map, Correctness, Hotspots]),
            [Hotspots, Correctness, Map, Practices]
        );
        let statics = MeasureTool::selection(&[Static]);
        let mut expected = MeasureTool::all_tools();
        expected.retain(|tool| !matches!(tool, Coverage | CorrectnessRun));
        assert_eq!(statics, expected);
        assert!(statics.contains(&FunctionRisk) && statics.contains(&Map));
        assert_eq!(
            MeasureTool::selection(&[CorrectnessRun, Static, Coverage, All]),
            MeasureTool::all_tools()
        );
    }
}
