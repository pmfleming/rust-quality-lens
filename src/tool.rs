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

    /// Whether the tool publishes typed rows rather than a JSON artifact.
    pub(crate) fn stores_rows(&self) -> bool {
        matches!(
            self,
            Self::Hotspots
                | Self::Reliability
                | Self::Clones
                | Self::EscapeHatches
                | Self::TypeHealth
                | Self::Coverage
                | Self::FunctionRisk
                | Self::Correctness
                | Self::CorrectnessRun
                | Self::Locality
                | Self::Leverage
                | Self::ModuleCohesion
                | Self::Map
                | Self::ArchitectureRules
                | Self::ApiHealth
                | Self::TestQuality
                | Self::BalanceRisk
                | Self::SemanticApi
                | Self::SourceExpansion
                | Self::Practices
        )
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

    fn semantic_output_file(&self) -> &'static str {
        match self {
            Self::SemanticApi => "semantic_api.json",
            Self::SourceExpansion => "source_expansion.json",
            _ => unreachable!("non-semantic tool has no semantic artifact"),
        }
    }

    pub(crate) fn output_file(&self) -> &'static str {
        match self {
            Self::Hotspots => "hotspots.json",
            Self::Clones => "clones.json",
            Self::EscapeHatches => "rust_escape_hatches.json",
            Self::TypeHealth => "type_health.json",
            Self::Reliability => "reliability_findings.json",
            Self::BalanceRisk => "balance_risk.json",
            Self::ArchitectureRules => "architecture_rules.json",
            Self::TestQuality => "test_quality.json",
            Self::ApiHealth => "api_health.json",
            Self::SemanticApi | Self::SourceExpansion => self.semantic_output_file(),
            Self::Correctness | Self::CorrectnessRun => "correctness_review.json",
            Self::Locality => "locality_metrics.json",
            Self::Leverage => "leverage_metrics.json",
            Self::ModuleCohesion => "module_cohesion.json",
            Self::Map => "map.json",
            Self::Coverage => "coverage.json",
            Self::FunctionRisk => "function_risk.json",
            Self::Practices | Self::SlowPractices => "rust_practices.json",
            Self::All => unreachable!("all has no direct output file"),
        }
    }
}
