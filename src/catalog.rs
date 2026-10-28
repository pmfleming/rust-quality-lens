use crate::{config::LensConfig, tool::MeasureTool};
use anyhow::Result;
use serde_json::{Value, json};

pub(crate) fn print_catalog(config: &LensConfig) -> Result<()> {
    let tasks: Vec<Value> = task_definitions()
        .into_iter()
        .map(|task| {
            let output_files = if matches!(task.tool, MeasureTool::Correctness) {
                vec!["correctness_review.json", "test_catalog.json"]
            } else {
                vec![task.tool.output_file()]
            };
            json!({
                "id": task.id,
                "category": task.category,
                "subcategory": task.subcategory,
                "title": task.title,
                "description": task.description,
                "commands": [["rqlens", "measure", task.tool.name()]],
                "output_artifacts": output_files.iter().map(|file| format!("target/analysis/{file}")).collect::<Vec<_>>(),
                "absolute_output_artifacts": output_files.iter().map(|file| config.output_dir.join(file).to_string_lossy().to_string()).collect::<Vec<_>>(),
                "depends_on": task.dependencies(),
                "expensive": task.expensive(),
                "supports_individual_run": true,
                "lens": "rust-quality-lens",
                "tool": task.tool.name(),
                "aliases": task.aliases,
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "version": 1,
            "project_name": config.project_name,
            "analysis_root": config.output_dir,
            "categories": [
                {"id": "quality", "title": "Quality Review"},
                {"id": "correctness", "title": "Correctness Review"},
                {"id": "map", "title": "Map"}
            ],
            "tasks": tasks,
            "design_review_rubric": crate::design_review::rubric(),
            "blocking_rule_contracts": serde_json::from_str::<Value>(include_str!("../contracts/blocking-rules.json"))?
        }))?
    );
    Ok(())
}

struct TaskDefinition {
    tool: MeasureTool,
    id: &'static str,
    aliases: Vec<&'static str>,
    category: &'static str,
    subcategory: &'static str,
    title: &'static str,
    description: &'static str,
}

impl TaskDefinition {
    fn dependencies(&self) -> &[&str] {
        match self.tool {
            MeasureTool::TestQuality => &["correctness.catalog"],
            MeasureTool::FunctionRisk => &["quality.hotspots", "correctness.coverage"],
            MeasureTool::Map => &[
                "quality.hotspots",
                "correctness.catalog",
                "quality.locality_dynamic",
                "quality.locality_leverage",
            ],
            _ => &[],
        }
    }

    fn expensive(&self) -> bool {
        matches!(
            self.tool,
            MeasureTool::SemanticApi
                | MeasureTool::SourceExpansion
                | MeasureTool::CompilerInventory
                | MeasureTool::Practices
                | MeasureTool::CorrectnessRun
                | MeasureTool::Coverage
        )
    }
}

fn task_definitions() -> Vec<TaskDefinition> {
    vec![
        TaskDefinition {
            tool: MeasureTool::Hotspots,
            id: "quality.hotspots",
            aliases: vec![],
            category: "quality",
            subcategory: "hotspots",
            title: "Hotspots",
            description: "Reports cyclomatic and cognitive complexity plus versioned Halstead counts and effort; ranks function and module branch, path, nesting, and size pressure using separate RQLens-specific proxies.",
        },
        TaskDefinition {
            tool: MeasureTool::Clones,
            id: "quality.clones",
            aliases: vec![],
            category: "quality",
            subcategory: "clones",
            title: "Clones",
            description: "Finds repeated token and AST-like code structures.",
        },
        TaskDefinition {
            tool: MeasureTool::EscapeHatches,
            id: "quality.escape_hatches",
            aliases: vec!["quality.escape-hatches"],
            category: "quality",
            subcategory: "safety",
            title: "Rust Escape Hatches",
            description: "Tracks unsafe, FFI, raw memory, globals, glob imports, and lint suppressions.",
        },
        TaskDefinition {
            tool: MeasureTool::Reliability,
            id: "quality.reliability",
            aliases: vec!["quality.safety-contracts"],
            category: "quality",
            subcategory: "safety",
            title: "Safety and Reliability Findings",
            description: "Reports undocumented unsafe contracts and explicit panic paths as source evidence.",
        },
        TaskDefinition {
            tool: MeasureTool::BalanceRisk,
            id: "quality.balance_risk",
            aliases: vec![],
            category: "quality",
            subcategory: "reliability",
            title: "Manual Entry/Exit Balance Risk",
            description: "Opt-in configured receiver protocols: authored manual sites, baseline increases and potential unbalanced paths with explicit unknowns; advisory, not compiler proof. Not included in measure all.",
        },
        TaskDefinition {
            tool: MeasureTool::ArchitectureRules,
            id: "quality.architecture_rules",
            aliases: vec!["quality.boundaries"],
            category: "quality",
            subcategory: "architecture",
            title: "Architecture Rules",
            description: "Evaluates configured Cargo-qualified module dependency boundaries.",
        },
        TaskDefinition {
            tool: MeasureTool::TestQuality,
            id: "quality.test_quality",
            aliases: vec![],
            category: "correctness",
            subcategory: "tests",
            title: "Test Quality",
            description: "Reviews test evidence and declared behavior ownership; syntax hints and coverage do not establish test value.",
        },
        TaskDefinition {
            tool: MeasureTool::ApiHealth,
            id: "quality.api_health",
            aliases: vec!["quality.documentation"],
            category: "quality",
            subcategory: "api",
            title: "API Documentation Health",
            description: "Measures authored documentation model v2 and production file-count policy obligations, with explicit hidden/test/unknown scope and no correctness claim.",
        },
        TaskDefinition {
            tool: MeasureTool::SemanticApi,
            id: "quality.semantic_api",
            aliases: vec!["quality.public_api"],
            category: "quality",
            subcategory: "api",
            title: "Reachable Public API",
            description: "Optional rustdoc-JSON format-57 library export/docs/trait/provenance enrichment, or legacy cargo-public-api signatures; bounded selected cfg(doc) scope, not Step4 policy or whole-language certification.",
        },
        TaskDefinition {
            tool: MeasureTool::CompilerInventory,
            id: "quality.compiler_inventory",
            aliases: vec![],
            category: "quality",
            subcategory: "types",
            title: "Compiler Inventory",
            description: "Opt-in pinned rustc HIR inventory after macro expansion and cfg selection; includes per-context compiler-owned types and impls without source-calibrated scores.",
        },
        TaskDefinition {
            tool: MeasureTool::SourceExpansion,
            id: "quality.source_expansion",
            aliases: vec![],
            category: "quality",
            subcategory: "semantics",
            title: "Source Expansion Observations",
            description: "Opt-in item/impl macro expansion evidence; does not certify cfg, generated facts or compiler ownership. Not included in measure all.",
        },
        TaskDefinition {
            tool: MeasureTool::TypeHealth,
            id: "quality.type_health",
            aliases: vec!["quality.type-health"],
            category: "quality",
            subcategory: "structure",
            title: "Type Health",
            description: "Ranks syntax-based type pressure, or emits unscored compiler-resolved per-context type/impl counts when a compiler inventory driver is configured.",
        },
        TaskDefinition {
            tool: MeasureTool::Practices,
            id: "quality.rust_practices",
            aliases: vec!["quality.verification"],
            category: "quality",
            subcategory: "standards",
            title: "Rust Practices",
            description: "Runs official gates and opt-in Clippy profiles; finite stable API aliases require explicit executed capabilities, not arbitrary diagnostic absence.",
        },
        TaskDefinition {
            tool: MeasureTool::Locality,
            id: "quality.locality_dynamic",
            aliases: vec!["quality.locality"],
            category: "quality",
            subcategory: "locality",
            title: "Code Locality",
            description: "Measures dependency spread, hidden coupling, interface explicitness, and change locality.",
        },
        TaskDefinition {
            tool: MeasureTool::Leverage,
            id: "quality.locality_leverage",
            aliases: vec!["quality.leverage"],
            category: "quality",
            subcategory: "leverage",
            title: "Architecture Leverage",
            description: "Measures reach, invariant surface, divergence pressure, and co-change ripple.",
        },
        TaskDefinition {
            tool: MeasureTool::ModuleCohesion,
            id: "quality.module_cohesion",
            aliases: vec!["quality.change_entropy"],
            category: "quality",
            subcategory: "architecture",
            title: "Module Cohesion and Change Entropy",
            description: "Reports declaration diversity, shared-field/internal-call cohesion, Git change entropy, temporal coupling, change amplification and ownership concentration without treating them as defect predictions.",
        },
        TaskDefinition {
            tool: MeasureTool::Correctness,
            id: "correctness.catalog",
            aliases: vec![],
            category: "correctness",
            subcategory: "tests",
            title: "Correctness Catalog",
            description: "Discovers Rust tests and groups them by generic architecture area.",
        },
        TaskDefinition {
            tool: MeasureTool::CorrectnessRun,
            id: "correctness.all",
            aliases: vec![],
            category: "correctness",
            subcategory: "tests",
            title: "All Tests",
            description: "Runs the full Rust test suite and attaches status to the correctness catalog.",
        },
        TaskDefinition {
            tool: MeasureTool::Coverage,
            id: "correctness.coverage",
            aliases: vec![],
            category: "correctness",
            subcategory: "coverage",
            title: "Test Coverage",
            description: "Runs cargo-llvm-cov and reports line, region, function, and branch coverage by Rust module.",
        },
        TaskDefinition {
            tool: MeasureTool::FunctionRisk,
            id: "correctness.function_risk",
            aliases: vec!["quality.crap"],
            category: "correctness",
            subcategory: "risk",
            title: "Function Risk",
            description: "Combines function cyclomatic complexity with fresh executable-line coverage using the CRAP formula.",
        },
        TaskDefinition {
            tool: MeasureTool::Map,
            id: "map.architecture",
            aliases: vec![],
            category: "map",
            subcategory: "architecture",
            title: "Architecture Map",
            description: "Builds module health, dependency, and risk map data.",
        },
    ]
}
