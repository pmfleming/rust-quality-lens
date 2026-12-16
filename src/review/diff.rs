//! Unified-diff parsing. Hunk headers describe context spans, not changed lines.
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

#[derive(Default)]
pub(super) struct DiffScope {
    pub(super) paths: BTreeSet<String>,
    pub(super) additions: BTreeMap<String, Vec<[u64; 2]>>,
}

pub(super) fn parse(text: &str) -> Result<DiffScope> {
    let mut parser = Parser::default();
    for (index, line) in text.lines().enumerate() {
        let result = parser.line(line);
        result.with_context(|| format!("invalid diff at line {}", index + 1))?;
    }
    ensure!(
        parser.hunk.is_none_or(|hunk| hunk.finished()),
        "truncated diff hunk"
    );
    Ok(parser.scope)
}

/// The diff read so far and the current file's paths and open hunk.
#[derive(Default)]
struct Parser {
    scope: DiffScope,
    old_path: Option<String>,
    new_path: Option<String>,
    hunk: Option<Hunk>,
}

impl Parser {
    fn line(&mut self, line: &str) -> Result<()> {
        if line == "\\ No newline at end of file" {
            return Ok(());
        }
        if let Some(active) = self.hunk.as_mut()
            && !active.finished()
        {
            let added = active.consume(line)?;
            if added {
                let number = active.new_line - 1;
                record_addition(&mut self.scope, self.new_path.as_deref(), number);
            }
            return Ok(());
        }
        if line.starts_with("@@") {
            return self.start_hunk(line);
        }
        self.header(line)
    }

    fn header(&mut self, line: &str) -> Result<()> {
        match line.split_once(' ') {
            Some(("diff", raw)) if raw.starts_with("--git ") => {
                self.old_path = None;
                self.new_path = None;
                self.hunk = None;
            }
            Some(("diff", raw)) if raw.starts_with("--cc ") || raw.starts_with("--combined ") => {
                bail!("combined diffs are unsupported; supply a unified diff against one parent");
            }
            Some(("---", raw)) => {
                self.old_path = header_path(raw, "a/")?;
                self.new_path = None;
            }
            Some(("+++", raw)) => {
                self.new_path = header_path(raw, "b/")?;
                if let Some(path) = self.new_path.as_ref().or(self.old_path.as_ref()) {
                    self.scope.paths.insert(path.clone());
                }
            }
            Some(("rename" | "copy", raw)) if raw.starts_with("to ") => self.renamed(&raw[3..])?,
            _ => {}
        }
        Ok(())
    }

    /// A rename or copy header names the file's new path.
    fn renamed(&mut self, raw: &str) -> Result<()> {
        let path = checked_path(decode_path(raw)?)?;
        self.scope.paths.insert(path.clone());
        self.new_path = Some(path);
        Ok(())
    }

    fn start_hunk(&mut self, line: &str) -> Result<()> {
        ensure!(
            self.old_path.is_some() || self.new_path.is_some(),
            "hunk has no file header"
        );
        self.hunk = Some(Hunk::parse(line)?);
        Ok(())
    }
}

fn record_addition(scope: &mut DiffScope, path: Option<&str>, number: u64) {
    let Some(path) = path else {
        return;
    };
    let ranges = scope.additions.entry(path.to_string()).or_default();
    if let Some(last) = ranges.last_mut()
        && last[1].checked_add(1) == Some(number)
    {
        last[1] = number;
    } else {
        ranges.push([number, number]);
    }
}

struct Hunk {
    old_remaining: u64,
    new_remaining: u64,
    new_line: u64,
}

impl Hunk {
    fn parse(line: &str) -> Result<Self> {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        ensure!(
            parts.len() >= 4 && parts[0] == "@@" && parts[3] == "@@",
            "invalid hunk header"
        );
        let (_, old_remaining) = range(parts[1], '-')?;
        let (new_line, new_remaining) = range(parts[2], '+')?;
        Ok(Self {
            old_remaining,
            new_remaining,
            new_line,
        })
    }

    fn finished(&self) -> bool {
        self.old_remaining == 0 && self.new_remaining == 0
    }

    fn consume(&mut self, line: &str) -> Result<bool> {
        let prefix = line.as_bytes().first().copied();
        ensure!(
            matches!(prefix, Some(b' ' | b'+' | b'-')),
            "truncated or invalid hunk body"
        );
        if prefix != Some(b'+') {
            self.old_remaining = self
                .old_remaining
                .checked_sub(1)
                .context("too many old hunk lines")?;
        }
        if prefix != Some(b'-') {
            self.new_remaining = self
                .new_remaining
                .checked_sub(1)
                .context("too many new hunk lines")?;
            self.new_line = self.new_line.checked_add(1).context("hunk line overflow")?;
        }
        Ok(prefix == Some(b'+'))
    }
}

fn range(text: &str, prefix: char) -> Result<(u64, u64)> {
    let text = text.strip_prefix(prefix).context("invalid hunk range")?;
    let (start, count) = text.split_once(',').unwrap_or((text, "1"));
    let start: u64 = start.parse()?;
    let count: u64 = count.parse()?;
    ensure!(count == 0 || start > 0, "nonempty hunk starts at line zero");
    start.checked_add(count).context("hunk range overflow")?;
    Ok((start, count))
}

fn header_path(raw: &str, prefix: &str) -> Result<Option<String>> {
    let decoded = decode_path(raw)?;
    if decoded == "/dev/null" {
        return Ok(None);
    }
    let path = decoded.strip_prefix(prefix).unwrap_or(&decoded).to_string();
    checked_path(path).map(Some)
}

fn checked_path(path: String) -> Result<String> {
    ensure!(
        !path.is_empty() && !path.contains(['\n', '\r', '\0']),
        "unsupported diff filename"
    );
    // Treat backslashes as separators for this check even on Unix, preventing
    // a diff from escaping its project when consumed on another platform.
    let portable = path.replace('\\', "/");
    ensure!(
        Path::new(&portable)
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir)),
        "diff path must be project-relative"
    );
    Ok(path)
}

fn decode_path(raw: &str) -> Result<String> {
    if !raw.starts_with('"') {
        // Traditional unified diffs append a timestamp after a tab.
        return Ok(raw.split('\t').next().unwrap_or(raw).to_string());
    }
    let mut decoded = Vec::new();
    let mut bytes = raw.as_bytes()[1..].iter().copied();
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => {
                return String::from_utf8(decoded)
                    .context("non-UTF-8 diff filenames are unsupported");
            }
            b'\\' => {
                decoded.push(decode_escape(&mut bytes)?);
            }
            byte => decoded.push(byte),
        }
    }
    bail!("unterminated quoted filename")
}

fn decode_escape(bytes: &mut impl Iterator<Item = u8>) -> Result<u8> {
    let escaped = bytes.next().context("unfinished filename escape")?;
    match escaped {
        b'0'..=b'7' => {
            let mut value = u16::from(escaped - b'0');
            for _ in 0..2 {
                let digit = bytes.next().context("unfinished octal filename escape")?;
                ensure!(
                    (b'0'..=b'7').contains(&digit),
                    "invalid octal filename escape"
                );
                value = value * 8 + u16::from(digit - b'0');
            }
            u8::try_from(value).context("octal filename escape exceeds one byte")
        }
        b'a' => Ok(7),
        b'b' => Ok(8),
        b't' => Ok(b'\t'),
        b'n' => Ok(b'\n'),
        b'v' => Ok(11),
        b'f' => Ok(12),
        b'r' => Ok(b'\r'),
        b'\\' => Ok(b'\\'),
        b'"' => Ok(b'"'),
        _ => bail!("invalid filename escape"),
    }
}

/// The diff to review: `diff_file` when given, else `git diff` from
/// `changed_since` (default `HEAD`).
pub(super) fn read(
    project_root: &Path,
    changed_since: Option<&str>,
    diff_file: Option<&Path>,
) -> Result<String> {
    if let Some(diff_file) = diff_file {
        return std::fs::read_to_string(diff_file)
            .with_context(|| format!("reading diff file {}", diff_file.display()));
    }
    git_diff(project_root, changed_since.unwrap_or("HEAD"))
}

fn git_diff(project_root: &Path, base: &str) -> Result<String> {
    let output = crate::command_runner::checked_output(
        std::process::Command::new("git")
            .args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--relative",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--unified=0",
                base,
                "--",
            ])
            .current_dir(project_root),
        crate::command_runner::DEFAULT_TIMEOUT,
    )
    .with_context(|| format!("running git diff from {}", project_root.display()))?;
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use anyhow::Result;

    #[test]
    fn additions_deletions_renames_and_multiple_hunks_stay_scoped() -> Result<()> {
        for (diff, changed_line) in [
            (
                "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,7 +1,7 @@\n one\n two\n three\n-old\n+new\n five\n six\n seven\n",
                4,
            ),
            (
                "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n--- old\n+++ b/not-a-file.rs\n",
                1,
            ),
        ] {
            let scope = parse(diff)?;
            assert_eq!(scope.paths.len(), 1, "{diff}");
            assert_eq!(
                scope.additions["src/lib.rs"],
                [[changed_line, changed_line]],
                "{diff}"
            );
        }
        let scope = parse(
            "--- a/src/old.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\ndiff --git a/src/new.rs b/src/new.rs\n--- /dev/null\n+++ b/src/new.rs\n@@ -0,0 +1,2 @@\n+first\n+second\n\\ No newline at end of file\n@@ -5,0 +8 @@\n+later\ndiff --git a/src/a.rs b/src/b.rs\nrename from src/a.rs\nrename to src/b.rs\n",
        )?;
        assert!(scope.paths.contains("src/old.rs"));
        assert!(scope.paths.contains("src/b.rs"));
        assert!(!scope.additions.contains_key("src/old.rs"));
        assert_eq!(scope.additions["src/new.rs"], [[1, 2], [8, 8]]);
        Ok(())
    }

    #[test]
    fn malformed_and_unsupported_diffs_fail_explicitly() {
        for text in [
            "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n",
            "--- a/a.rs\n+++ b/a.rs\n@@ -1 +18446744073709551615 @@\n",
            "--- a/a.rs\n+++ b/../outside.rs\n",
            "+++ \"b/broken\\999.rs\"\n",
            "diff --cc src/lib.rs\n",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }
}
