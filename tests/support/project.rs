//! A throwaway Cargo project measured through the real `rqlens` binary.
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// `rqlens` recording no run history, with the suite's shared helper cache.
pub fn rqlens() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rqlens"));
    command.env("RQLENS_RUNS_DB", "off").env(
        "RQLENS_CACHE_DIR",
        concat!(env!("CARGO_TARGET_TMPDIR"), "/rqlens-cache"),
    );
    command
}

/// `rqlens <args> --config <root>/rqlens.toml`, run from `root`.
pub fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = rqlens();
    command
        .args(args)
        .arg("--config")
        .arg(root.join("rqlens.toml"))
        .current_dir(root);
    command
}

/// Runs `command`, failing with its output unless it succeeded exactly when
/// `success` says.
pub fn expect(command: &mut Command, success: bool) -> Result<Output> {
    let output = command.output()?;
    anyhow::ensure!(
        output.status.success() == success,
        "{command:?}: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

/// Writes each `(path, text)` under `root`, creating parent directories.
pub fn write_files(root: &Path, files: &[(&str, &str)]) -> Result<()> {
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().context("fixture parent")?)?;
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// `cargo fmt` the fixture at `root`, so formatting checks start clean.
pub fn cargo_fmt(root: &Path) -> Result<()> {
    let mut format = Command::new("cargo");
    format
        .args(["fmt", "--manifest-path"])
        .arg(root.join("Cargo.toml"));
    expect(&mut format, true)?;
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
        write_files(self.path(), &[(relative, text)])?;
        Ok(self)
    }

    /// Adds `text` to the end of `relative`.
    pub fn append(&self, relative: &str, text: &str) -> Result<&Self> {
        self.write(relative, &format!("{}{text}", self.read(relative)?))
    }

    /// Replaces `from` with `to` in `relative`.
    pub fn replace(&self, relative: &str, from: &str, to: &str) -> Result<&Self> {
        self.write(relative, &self.read(relative)?.replace(from, to))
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

    /// `git init` and one commit of everything.
    pub fn commit_all(&self, message: &str) -> Result<()> {
        self.git(&["init", "-q"])?;
        self.git(&["add", "."])?;
        self.git(&["commit", "-qm", message])
    }

    /// `rqlens <args> --config <this project>`, run from the project root.
    pub fn command(&self, args: &[&str]) -> Command {
        command(self.path(), args)
    }

    pub fn rqlens(&self, args: &[&str]) -> Result<Output> {
        Ok(self.command(args).output()?)
    }

    /// `rqlens <args>`, which must succeed exactly when `success` says.
    pub fn expect(&self, args: &[&str], success: bool) -> Result<Output> {
        expect(&mut self.command(args), success)
    }

    /// Like [`Self::rqlens`], failing with its stderr unless it succeeds.
    pub fn run(&self, args: &[&str]) -> Result<Output> {
        self.expect(args, true)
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
