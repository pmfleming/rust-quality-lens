use super::{Files, mark, summaries};
use crate::facts::CodeClass::{self, ExternalTests, InlineTests, Project};
use crate::facts::{FileFacts, LineSpan};
use crate::producers::clones::Groups;
use crate::schema::{CloneGroup, CloneInstance};

/// A project file whose lines 10 to 20 are an inline test module, an inline
/// test file and an external test file.
fn facts() -> [FileFacts; 3] {
    let fact = |path: &str, class: CodeClass, lines: usize| {
        let mut fact = FileFacts::test_fact(path, path);
        fact.code_class = class;
        fact.source.source_nonblank_line_count = lines;
        fact
    };
    let mut project = fact("src/a.rs", Project, 30);
    project.test_only_spans = vec![LineSpan {
        start_line: 10,
        end_line: 20,
    }];
    project.test_only_nonblank_line_count = 10;
    [
        project,
        fact("src/a/tests.rs", InlineTests, 20),
        fact("tests/b.rs", ExternalTests, 40),
    ]
}

fn member(hash: &str, path: &str, start: usize, end: usize) -> CloneInstance {
    CloneInstance {
        engine: "ast".into(),
        hash: hash.into(),
        path: path.into(),
        start_line: Some(start),
        end_line: Some(end),
        ..CloneInstance::default()
    }
}

#[test]
fn a_clone_group_is_project_code_when_any_member_is() {
    let facts = facts();
    let files = Files::new(facts.iter());
    let groups = ["mixed", "tests", "external", "straddles"].map(|hash| CloneGroup {
        engine: "ast".into(),
        hash: hash.into(),
        ..CloneGroup::default()
    });
    let mut groups = Groups {
        groups: groups.to_vec(),
        instances: vec![
            member("mixed", "src/a.rs", 1, 5),
            member("mixed", "tests/b.rs", 1, 5),
            member("tests", "src/a.rs", 12, 15),
            member("tests", "tests/b.rs", 7, 9),
            member("external", "tests/b.rs", 1, 3),
            member("external", "tests/b.rs", 7, 9),
            member("straddles", "src/a.rs", 8, 12),
            member("straddles", "src/a/tests.rs", 1, 5),
        ],
        ..Groups::default()
    };
    mark(&mut groups, &files);
    let members = groups.instances.iter().map(|row| row.code_class.as_str());
    assert_eq!(
        members.collect::<Vec<_>>(),
        [
            "project",
            "external_tests",
            "inline_tests",
            "external_tests",
            "external_tests",
            "external_tests",
            // Partly outside the test module: project code.
            "project",
            "inline_tests",
        ]
    );
    let classes = groups.groups.iter().map(|row| row.code_class.as_str());
    assert_eq!(
        classes.collect::<Vec<_>>(),
        ["project", "inline_tests", "external_tests", "project"]
    );
}

#[test]
fn duplication_is_counted_within_each_class() {
    let facts = facts();
    let files = Files::new(facts.iter());
    let duplicated = [("src/a.rs", 3), ("src/a.rs", 12), ("tests/b.rs", 1)]
        .into_iter()
        .collect();
    let rows = summaries(&duplicated, &files, &facts)
        .into_iter()
        .map(|row| {
            (
                row.code_class,
                row.duplicated_line_count,
                row.source_nonblank_line_count,
                row.duplication_percent,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("project".to_string(), 1, 20, 5.0),
            ("inline_tests".to_string(), 1, 30, 3.33),
            ("external_tests".to_string(), 1, 40, 2.5),
        ]
    );
}
