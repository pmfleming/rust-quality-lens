//! `check` and `enforce` print the policy report on stdout. Tests keep the
//! latest one beside the evidence so later assertions can read it back.
use std::path::Path;

pub fn keep(analysis: &Path, args: &[&str], stdout: &[u8]) {
    if !matches!(args.first(), Some(&"check" | &"enforce")) {
        return;
    }
    let text = String::from_utf8_lossy(stdout);
    let start = if text.starts_with('{') {
        Some(0)
    } else {
        text.find("\n{").map(|index| index + 1)
    };
    if let Some(start) = start {
        let _ = std::fs::create_dir_all(analysis);
        let _ = std::fs::write(analysis.join("policy_report.json"), &text[start..]);
    }
}
