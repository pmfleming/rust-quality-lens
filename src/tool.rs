use clap::ValueEnum;

/// Standard measurement producers exposed by the CLI and artifact contracts.
#[derive(Clone, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum MeasureTool {
    All,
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
