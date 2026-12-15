//! Shared path and identity utilities for the bundled syntax extractors.

/// Authored documentation inventory with explicit hidden/generated-scope limits.
pub mod documentation;
/// Which unexpanded macros and attributes can change a syntax inventory.
pub mod expansion;
/// Syntax-token Halstead counts; not a prediction of implementation time.
pub mod halstead;
/// Snapshot-local type bindings; not compiler or external API reachability.
pub mod lexical;
/// Adjacent comment-token rationales for unsafe operations, not soundness proofs.
pub mod safety_comments;

use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;

/// Runs a helper and reports failures consistently at the process boundary.
pub fn exit_on_error(run: fn() -> Result<(), Box<dyn std::error::Error>>) {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

/// Writes `value` to standard output as one line of compact JSON.
///
/// # Errors
/// Returns an error when serialization or writing fails.
pub fn write_json(value: &impl serde::Serialize) -> Result<(), Box<dyn std::error::Error>> {
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

/// Qualifies a name with its enclosing module path.
pub fn qualify(module_stack: &[String], name: &str) -> String {
    if module_stack.is_empty() {
        name.to_string()
    } else {
        format!("{}::{name}", module_stack.join("::"))
    }
}

/// The source paths listed in the one paths file named on the command line,
/// or `None` when `--help` asked for `usage` instead.
///
/// # Errors
/// Returns an error, after printing `usage`, unless exactly one argument is
/// given, and an error when the paths file cannot be read.
pub fn paths_argument(usage: &str) -> Result<Option<Vec<String>>, Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        eprintln!("{usage}");
        return Ok(None);
    }
    if args.len() != 2 {
        eprintln!("{usage}");
        return Err("expected exactly one paths file argument".into());
    }
    Ok(Some(read_paths_file(&args[1])?))
}

/// Reads the newline-delimited source paths passed to an extraction helper.
///
/// # Errors
/// Returns an error when the file cannot be read as UTF-8 text.
pub fn read_paths_file(path: &str) -> Result<Vec<String>, String> {
    let content = fs::read_to_string(path)
        .map_err(|error| format!("error reading paths file '{path}': {error}"))?;
    Ok(content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect())
}

/// Normalizes path separators for stable cross-platform artifact identities.
pub fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

/// Derives a module key relative to the configured source roots.
pub fn module_key_for_path(path: &str) -> String {
    let normalized = normalize_path(path);
    let mut rel = normalized.as_str();
    if let Some(roots) = env::var_os("RQLENS_SOURCE_ROOTS") {
        for root in env::split_paths(&roots) {
            let root = normalize_path(&root.to_string_lossy());
            let root = root.trim_end_matches('/');
            if normalized == root {
                rel = Path::new(&normalized)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(&normalized);
                break;
            }
            if let Some(rest) = normalized.strip_prefix(&format!("{root}/")) {
                rel = rest;
                break;
            }
        }
    }
    let without_src = rel.strip_prefix("src/").unwrap_or(rel);
    let without_extension = without_src.strip_suffix(".rs").unwrap_or(without_src);
    Path::new(without_extension)
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .filter(|part| *part != "mod")
        .collect::<Vec<_>>()
        .join("::")
}

/// Computes standard 64-bit FNV-1a over the input's UTF-8 bytes.
///
/// The result is exactly 16 lowercase hexadecimal digits, including leading zeros.
/// Clone detection uses this reproducible key. It provides neither collision-resistant
/// integrity checking nor authentication; a match is not proof of equal inputs. Callers handling
/// untrusted identities must not treat a matching hash as a security boundary.
///
/// ```
/// use rust_quality_lens_helpers::stable_hash;
/// assert_eq!(stable_hash("hello"), "a430d84680aabd0b");
/// ```
#[must_use = "hashing has no side effects; use the returned identity"]
pub fn stable_hash(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::{module_key_for_path, normalize_path, qualify, read_paths_file};

    #[test]
    fn paths_become_stable_module_identities() -> Result<(), String> {
        assert_eq!(qualify(&[], "f"), "f");
        assert_eq!(qualify(&["a".into(), "b".into()], "f"), "a::b::f");
        assert_eq!(normalize_path(r"src\a\b.rs"), "src/a/b.rs");
        for (path, key) in [
            ("src/a/b.rs", "a::b"),
            ("src/a/mod.rs", "a"),
            (r"src\a\c.rs", "a::c"),
        ] {
            assert_eq!(module_key_for_path(path), key, "{path}");
        }
        let file = std::env::temp_dir().join(format!("rqlens-paths-{}", std::process::id()));
        std::fs::write(&file, " src/a.rs \n\nsrc/b.rs\n").map_err(|error| error.to_string())?;
        let paths = read_paths_file(&file.to_string_lossy());
        std::fs::remove_file(&file).map_err(|error| error.to_string())?;
        assert_eq!(paths?, ["src/a.rs", "src/b.rs"]);
        assert!(read_paths_file(&file.to_string_lossy()).is_err());
        Ok(())
    }
}
