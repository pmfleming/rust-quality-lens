//! Token-clone output pinned on a fixture whose clones overlap, nest and
//! repeat within and across files, as the producer published it before its
//! windows became spans of one joined token string.
use crate::{facts::RunContext, test_support::source_project, tool::MeasureTool};
use std::fs;

const LIB: &str = r#"pub fn first(values: &[u32]) -> u32 {
    let mut total = 0;
    for value in values {
        if *value > 10 {
            total += value * 2;
        } else {
            total += value + 1;
        }
    }
    let scaled = total * 3 + 7;
    if scaled > 100 { scaled - 100 } else { scaled }
}

pub fn second(items: &[u32]) -> u32 {
    let mut sum = 0;
    for item in items {
        if *item > 10 {
            sum += item * 2;
        } else {
            sum += item + 1;
        }
    }
    let scaled = sum * 3 + 7;
    if scaled > 100 { scaled - 100 } else { scaled }
}

pub fn outer(input: &[u32]) -> u32 {
    fn inner(data: &[u32]) -> u32 {
        let mut acc = 0;
        for entry in data {
            if *entry > 10 {
                acc += entry * 2;
            } else {
                acc += entry + 1;
            }
        }
        let scaled = acc * 3 + 7;
        if scaled > 100 { scaled - 100 } else { scaled }
    }
    inner(input) + inner(input)
}

pub fn flags(a: bool, b: bool, c: bool) -> bool {
    let one = a | b || c && a | c || b;
    let two = a || b | c && a || c | b;
    let three = a | b || c && a | c || b;
    let four = a || b | c && a || c | b;
    let five = a | b || c && a | c || b;
    let six = a || b | c && a || c | b;
    one && two || three && four || five && six
}

pub struct Shape {
    pub width: u32,
    pub height: u32,
}
"#;

const COPY: &str = r#"pub fn copied(values: &[u32]) -> u32 {
    let mut total = 0;
    for value in values {
        if *value > 10 {
            total += value * 2;
        } else {
            total += value + 1;
        }
    }
    let scaled = total * 3 + 7;
    if scaled > 100 { scaled - 100 } else { scaled }
}

pub fn twice(values: &[u32]) -> u32 {
    let mut total = 0;
    for value in values {
        if *value > 10 {
            total += value * 2;
        } else {
            total += value + 1;
        }
    }
    let mut again = 0;
    for value in values {
        if *value > 10 {
            again += value * 2;
        } else {
            again += value + 1;
        }
    }
    total + again
}

pub fn more_flags(a: bool, b: bool, c: bool) -> bool {
    let one = a | b || c && a | c || b;
    let two = a || b | c && a || c | b;
    let three = a | b || c && a | c || b;
    let four = a || b | c && a || c | b;
    one && two || three && four
}
"#;

/// Groups as `hash score instances files signals span`, then each member
/// as `hash path start-end snippet-digest`.
const EXPECTED: &[&str] = &[
    "f12caf31aa9ef757 10 2 2 cross-file x2 Some(8)",
    "37a1ceef721fb83c 20 4 2 cross-file x2 Some(12)",
    "a08b001340e9d359 25 5 2 cross-file x2 Some(10)",
    "d763d22cebf991f4 20 4 2 cross-file x2 Some(9)",
    "f12caf31aa9ef757 src/copy.rs Some(34)-Some(39) e763aab9063b1116",
    "f12caf31aa9ef757 src/lib.rs Some(43)-Some(50) 11e52fcef257594c",
    "37a1ceef721fb83c src/copy.rs Some(1)-Some(12) f02e9f5282e7b535",
    "37a1ceef721fb83c src/lib.rs Some(1)-Some(12) b47e19fa005a5fb7",
    "37a1ceef721fb83c src/lib.rs Some(14)-Some(25) d3168ccd5ad9adcb",
    "37a1ceef721fb83c src/lib.rs Some(28)-Some(39) ab616aa540aa1552",
    "a08b001340e9d359 src/copy.rs Some(1)-Some(10) 73df06dfebd697dd",
    "a08b001340e9d359 src/copy.rs Some(14)-Some(23) e918a8aa9bd89842",
    "a08b001340e9d359 src/lib.rs Some(1)-Some(10) 1ce704c925120127",
    "a08b001340e9d359 src/lib.rs Some(14)-Some(23) 981ef92f03ae8a23",
    "a08b001340e9d359 src/lib.rs Some(28)-Some(37) d444948a6512b7c8",
    "d763d22cebf991f4 src/copy.rs Some(1)-Some(9) 8010f75efb28a20f",
    "d763d22cebf991f4 src/copy.rs Some(14)-Some(22) c9d665640e3b893b",
    "d763d22cebf991f4 src/lib.rs Some(1)-Some(9) 0fbd3e418dd404f5",
    "d763d22cebf991f4 src/lib.rs Some(14)-Some(22) a63b3fb8c93eac92",
];

#[test]
fn overlapping_and_nested_token_clones_keep_their_published_form() -> anyhow::Result<()> {
    let (root, config) = source_project(Some(LIB))?;
    fs::write(root.path().join("src/copy.rs"), COPY)?;
    let context = RunContext::new(&config, &[MeasureTool::Clones])?;
    let mut groups = super::super::Groups::default();
    super::token_clone_rows(&mut groups, &context.source_files, &context.source_facts)?;
    let prefix = format!("{}/", crate::util::normalize_slashes(root.path()));
    let rendered = groups
        .groups
        .iter()
        .map(|group| {
            format!(
                "{} {} {} {} {} {:?}",
                group.hash,
                group.score,
                group.instance_count,
                group.file_count,
                group.signals,
                group.max_line_span
            )
        })
        .chain(groups.instances.iter().map(|member| {
            format!(
                "{} {} {:?}-{:?} {}",
                member.hash,
                member.path.trim_start_matches(&prefix),
                member.start_line,
                member.end_line,
                crate::util::stable_hash(member.snippet.as_deref().unwrap_or_default())
            )
        }))
        .collect::<Vec<_>>();
    assert_eq!(rendered, EXPECTED, "{rendered:#?}");
    Ok(())
}

#[test]
fn windows_count_only_inside_a_function() -> anyhow::Result<()> {
    let source = r#"fn calculate(input: usize) -> usize {
    let one = input + 1;
    let two = one + 2;
    let three = two + 3;
    let four = three + 4;
    let five = four + 5;
    let six = five + 6;
    let seven = six + 7;
    let eight = seven + 8;
    eight
}"#;
    let token_re = regex::Regex::new(super::TOKEN_PATTERN)?;
    let file = |ranges: &[(usize, usize)]| {
        super::TokenFile::new("src/lib.rs".into(), source.into(), &token_re, ranges)
    };
    assert!(file(&[]).windows.is_empty());
    assert!(
        file(&[(2, 4), (5, 11)]).windows.is_empty(),
        "no one range holds a window"
    );
    let inside = file(&[(1, 11)]);
    assert_eq!(
        inside.windows.len(),
        inside.tokens.len() + 1 - super::CLONE_WINDOW_TOKENS
    );
    // A nested function's range lies within its parent's.
    assert_eq!(file(&[(3, 6), (1, 11)]).windows, inside.windows);
    let key = inside.key(0);
    assert!(key.starts_with("fn|ID|(|ID|:|ID|)|->|ID|{|let|ID|=|ID|+|LIT|;"));
    assert_eq!(key.split('|').count(), super::CLONE_WINDOW_TOKENS);
    Ok(())
}
