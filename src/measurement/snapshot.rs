use anyhow::{Result, ensure};
use serde_json::Value;

use crate::config::LensConfig;
use crate::toolchain::ToolchainSnapshot;

pub(crate) struct InputSnapshot {
    pub(crate) fingerprint: Value,
    pub(crate) toolchain: ToolchainSnapshot,
}

impl InputSnapshot {
    pub(crate) fn capture(config: &LensConfig) -> Self {
        let _fingerprinting = crate::runs::phase("fingerprint");
        let toolchain = crate::toolchain::snapshot(&config.project_root);
        let fingerprint = crate::fingerprint::project_with_toolchain(config, &toolchain);
        Self {
            fingerprint,
            toolchain,
        }
    }

    /// Fails unless the inputs still match the snapshot. `checkpoint` says
    /// where the run is, such as `before publishing`.
    pub(crate) fn ensure_unchanged(
        &self,
        config: &LensConfig,
        checkpoint: &'static str,
    ) -> Result<()> {
        let current = config.input_fingerprint(checkpoint);
        // Stable incomplete inputs are still useful partial evidence. A change
        // in either contents or observability must never be certified instead.
        ensure!(
            current == self.fingerprint,
            "quality inputs changed during measurement; results were not published, rerun against stable inputs; changed components: {}",
            changed_components(&self.fingerprint, &current)
        );
        Ok(())
    }
}

fn changed_components(before: &Value, after: &Value) -> String {
    [
        "source_digest",
        "helper_digest",
        "config_digest",
        "file_count",
        "git",
        "toolchain",
        "complete",
        "read_errors",
        "algorithm",
    ]
    .into_iter()
    .filter(|key| before[*key] != after[*key])
    .map(|key| format!("{key}: {} -> {}", before[key], after[key]))
    .collect::<Vec<_>>()
    .join("; ")
}

#[cfg(test)]
mod tests {
    use super::InputSnapshot;
    use crate::config::LensConfig;
    use anyhow::Result;
    use std::fs;

    #[test]
    fn snapshot_detects_mid_run_edits_and_explicit_non_rust_inputs() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("src"))?;
        fs::create_dir(root.path().join("assets"))?;
        let source = root.path().join("src/lib.rs");
        fs::write(&source, "pub fn before() {}")?;
        let asset = root.path().join("assets/schema.json");
        fs::write(&asset, "before")?;
        let path = root.path().join("rqlens.toml");
        fs::write(
            &path,
            "source_roots = [\"src\"]\nfingerprint_inputs = [\"assets\"]\n",
        )?;
        let config = LensConfig::load(Some(path))?;
        for path in [&source, &asset] {
            let snapshot = InputSnapshot::capture(&config);
            snapshot.ensure_unchanged(&config, "test")?;
            crate::util::write_preserving_mtime(
                path,
                fs::read_to_string(path)?.replace("before", "after_"),
            )?;
            let error = snapshot.ensure_unchanged(&config, "test");
            assert!(error.is_err());
            assert!(format!("{error:?}").contains("source_digest"));
        }
        let mut missing = config.clone();
        missing.fingerprint_inputs.push(
            root.path()
                .join("missing.json")
                .to_string_lossy()
                .into_owned(),
        );
        let snapshot = InputSnapshot::capture(&missing);
        assert_eq!(snapshot.fingerprint["complete"], false);
        snapshot.ensure_unchanged(&missing, "test")?;
        Ok(())
    }
}
