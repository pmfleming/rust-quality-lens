//! A throwaway Cargo project measured through the real `rqlens` binary.
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// `rqlens <args> --config <root>/rqlens.toml`, run from `root`.
pub fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
    command.env("RQLENS_RUNS_DB", "off");
    command.env(
        "RQLENS_CACHE_DIR",
        concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
    );
    command
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root);
    command
}

/// `cargo fmt` the fixture at `root`, so formatting checks start clean.
pub fn cargo_fmt(root: &Path) -> Result<()> {
    let output = Command::new("cargo")
        .args(["fmt", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

pub struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    /// A single-package workspace named `name` whose `src/lib.rs` is `source`,
    /// with identity resolution disabled.
    pub fn library(name: &str, source: &str) -> Result<Self> {
        let project = Self::empty()?;
        project
            .write(
                "Cargo.toml",
                &format!(
                    "[package]\nname='{name}'\nversion='0.0.0'\nedition='2024'\n[workspace]\n"
                ),
            )?
            .write("src/lib.rs", source)?
            .config("")?;
        Ok(project)
    }

    /// [`Self::library`] measured into `analysis/` with `config` appended to
    /// its `rqlens.toml`, which then names `src` as the only source root.
    pub fn analysed(name: &str, source: &str, config: &str) -> Result<Self> {
        let project = Self::library(name, source)?;
        project.write(
            "rqlens.toml",
            &format!("source_roots = ['src']\noutput_dir = 'analysis'\n{config}"),
        )?;
        Ok(project)
    }

    pub fn empty() -> Result<Self> {
        Ok(Self {
            dir: tempfile::tempdir()?,
        })
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn join(&self, relative: &str) -> PathBuf {
        self.path().join(relative)
    }

    pub fn config_path(&self) -> PathBuf {
        self.join("rqlens.toml")
    }

    /// Writes `relative`, creating its parent directories.
    pub fn write(&self, relative: &str, text: &str) -> Result<&Self> {
        let path = self.join(relative);
        std::fs::create_dir_all(path.parent().context("fixture parent")?)?;
        std::fs::write(path, text)?;
        Ok(self)
    }

    pub fn read(&self, relative: &str) -> Result<String> {
        Ok(std::fs::read_to_string(self.join(relative))?)
    }

    /// `rqlens.toml`: `[rust] identity_resolution = 'disabled'` then `extra`.
    pub fn config(&self, extra: &str) -> Result<&Self> {
        self.write(
            "rqlens.toml",
            &format!("[rust]\nidentity_resolution = 'disabled'\n{extra}"),
        )
    }

    pub fn git(&self, args: &[&str]) -> Result<()> {
        let status = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(self.path())
            .status()?;
        anyhow::ensure!(status.success(), "git {args:?}");
        Ok(())
    }

    /// `rqlens <args> --config <this project>`, run from the project root.
    pub fn command(&self, args: &[&str]) -> Command {
        command(self.path(), args)
    }

    pub fn rqlens(&self, args: &[&str]) -> Result<Output> {
        Ok(self.command(args).output()?)
    }

    /// Like [`Self::rqlens`], failing with its stderr unless it succeeds.
    pub fn run(&self, args: &[&str]) -> Result<Output> {
        let output = self.rqlens(args)?;
        anyhow::ensure!(
            output.status.success(),
            "rqlens {args:?} failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(output)
    }

    /// Rows from this project's evidence store.
    pub fn query(&self, sql: &str) -> Result<Vec<Value>> {
        Ok(serde_json::from_slice(&self.run(&["query", sql])?.stdout)?)
    }

    /// The single row `sql` returns.
    pub fn row(&self, sql: &str) -> Result<Value> {
        self.query(sql)?
            .into_iter()
            .next()
            .with_context(|| format!("no rows for {sql}"))
    }
}
