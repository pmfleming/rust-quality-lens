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

/// Pairs of functions of the same shape whose fields, keys, methods or
/// paths differ: each pair was one token clone group while every name was
/// normalized.
const LOOK_ALIKES: &str = r#"pub fn person(source: &Person) -> Person {
    Person {
        name: source.name.clone(),
        email: source.email.clone(),
        phone: source.phone.clone(),
        city: source.city.clone(),
        country: source.country.clone(),
        age: source.age,
    }
}

pub fn order(input: &Order) -> Order {
    Order {
        id: input.id.clone(),
        item: input.item.clone(),
        price: input.price.clone(),
        store: input.store.clone(),
        buyer: input.buyer.clone(),
        count: input.count,
    }
}

pub fn totals(files: usize, failed: usize) -> Value {
    json!({
        "files": files,
        "failed": failed,
        "passed": files - failed,
        "ratio": failed * 100 / files,
        "state": "measured",
        "complete": true,
    })
}

pub fn timings(start: usize, end: usize) -> Value {
    json!({
        "start": start,
        "end": end,
        "length": start - end,
        "share": end * 100 / start,
        "unit": "milliseconds",
        "exact": true,
    })
}

pub fn window(builder: Builder, size: u32) -> Window {
    builder
        .width(size)
        .height(size)
        .title(size)
        .visible(size)
        .resizable(size)
        .decorated(size)
        .focused(size)
        .build()
}

pub fn server(builder: Builder, size: u32) -> Server {
    builder
        .port(size)
        .host(size)
        .threads(size)
        .timeout(size)
        .backlog(size)
        .workers(size)
        .retries(size)
        .build()
}

pub fn shape_name(shape: &Shape) -> &'static str {
    match shape {
        Shape::Circle(_) => "circle",
        Shape::Square(_) => "square",
        Shape::Line(_) => "line",
        Shape::Point(_) => "point",
        Shape::Arc(_) => "arc",
        _ => "other",
    }
}

pub fn colour_name(colour: &Colour) -> &'static str {
    match colour {
        Colour::Red(_) => "red",
        Colour::Green(_) => "green",
        Colour::Blue(_) => "blue",
        Colour::Black(_) => "black",
        Colour::White(_) => "white",
        _ => "other",
    }
}
"#;

/// Copies whose local names, literals and comments differ but whose fields,
/// methods and paths agree.
const COPIES: &str = r#"pub fn person(source: &Person) -> Person {
    Person {
        name: source.name.clone(),
        email: source.email.clone(),
        phone: source.phone.clone(),
        city: source.city.clone(),
        country: source.country.clone(),
        age: source.age,
    }
}

pub fn customer(origin: &Person) -> Person {
    Person {
        name: origin.name.clone(),
        email: origin.email.clone(),
        phone: origin.phone.clone(),
        city: origin.city.clone(),
        country: origin.country.clone(),
        age: origin.age,
    }
}

pub fn first_segment(raw: &str) -> bool {
    let raw = raw.trim_start_matches("::").trim_end_matches("::*");
    // A keyword alone names nothing.
    if matches!(raw, "crate" | "self" | "super") {
        return false;
    }
    let first = raw.split("::").next().expect("value.is_present");
    if matches!(first, "crate" | "self" | "super") {
        return true;
    }
    first.len() > 3
}

pub fn leading_segment(path: &str) -> bool {
    let path = path.trim_start_matches("::").trim_end_matches("::*");
    // The prefix alone matches everything.
    if matches!(path, "crate" | "self" | "super") {
        return false;
    }
    let head = path.split("::").next().expect("other.is_missing");
    if matches!(head, "crate" | "self" | "super") {
        return true;
    }
    head.len() > 3
}
"#;

/// Member spans of each token clone group found in `source`.
fn token_groups(source: &str) -> anyhow::Result<Vec<Vec<(usize, usize)>>> {
    let (_root, config) = source_project(Some(source))?;
    let context = RunContext::new(&config, &[MeasureTool::Clones])?;
    let mut groups = super::super::Groups::default();
    super::token_clone_rows(&mut groups, &context.source_files, &context.source_facts)?;
    Ok(groups
        .groups
        .iter()
        .map(|group| {
            groups
                .instances
                .iter()
                .filter(|member| member.hash == group.hash)
                .map(|member| (member.start_line.unwrap_or(0), member.end_line.unwrap_or(0)))
                .collect()
        })
        .collect())
}

#[test]
fn look_alikes_whose_fields_keys_methods_or_paths_differ_are_not_clones() -> anyhow::Result<()> {
    assert_eq!(
        token_groups(LOOK_ALIKES)?,
        Vec::<Vec<(usize, usize)>>::new()
    );
    Ok(())
}

#[test]
fn copies_with_other_local_names_literals_and_comments_are_clones() -> anyhow::Result<()> {
    let mut groups = token_groups(COPIES)?;
    groups.sort();
    assert_eq!(groups, [vec![(1, 10), (12, 21)], vec![(23, 34), (36, 47)]]);
    Ok(())
}

#[test]
fn only_referring_names_outside_literals_and_comments_are_kept() -> anyhow::Result<()> {
    let source = r###"fn f<'a>(item: &'a Item, end: usize) -> Value {
    let c = '"'; let q = '\''; // item.ignored: x
    let s = r#"inner.ignored "quoted" { key: 1 }"#;
    /* block.ignored /* nested.ignored */ still.ignored */
    for i in 0..end { item.count(i); }
    json!({"kept_key": c, "two words": q, other: Item::Variant { field: s }})
}"###;
    let token_re = regex::Regex::new(super::TOKEN_PATTERN)?;
    let mut kept = Vec::new();
    super::names::scan(source, &token_re, |token, _, keep| {
        if keep {
            kept.push(token);
        }
    });
    assert_eq!(
        kept,
        ["count", "kept_key", "other", "Item", "Variant", "field"]
    );
    Ok(())
}
