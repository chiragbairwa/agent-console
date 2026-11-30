//! Port of the docpath tests in `tests/viewer.test.ts`.

use ac_core::docpath::{DocLink, doc_links, doc_url, rel_inside, safe_rel};

fn link(start: usize, path: &str) -> DocLink {
    DocLink {
        start,
        path: path.into(),
    }
}

#[test]
fn safe_rel_a_normal_path_stays_dot_parts_and_doubled_slashes_go() {
    assert_eq!(safe_rel("docs/plan.md").as_deref(), Some("docs/plan.md"));
    assert_eq!(safe_rel("./docs//a.html").as_deref(), Some("docs/a.html"));
    assert_eq!(safe_rel("docs\\win.md").as_deref(), Some("docs/win.md"));
}

#[test]
fn safe_rel_dotdot_hidden_parts_control_characters_drive_letters_and_an_empty_path_are_refused() {
    for p in [
        "../x.md",
        "a/../../x.md",
        ".env",
        "a/.git/config",
        ".claude/plans/p.md",
        "a\0b.md",
        "a\nb.md",
        "C:/x.md",
        "",
        "/",
        ".",
    ] {
        assert_eq!(safe_rel(p), None, "{p:?}");
    }
}

#[test]
fn rel_inside_an_absolute_path_below_the_root_gives_its_relative_path() {
    assert_eq!(
        rel_inside("/r/app", "/r/app/docs/a.md").as_deref(),
        Some("docs/a.md")
    );
    assert_eq!(
        rel_inside("/r/app/", "/r/app/a.md").as_deref(),
        Some("a.md")
    );
}

#[test]
fn rel_inside_a_path_outside_the_root_a_sibling_with_the_same_prefix_or_a_tilde_path_is_refused() {
    assert_eq!(rel_inside("/r/app", "/r/other/a.md"), None);
    assert_eq!(rel_inside("/r/app", "/r/app2/a.md"), None);
    assert_eq!(rel_inside("/r/app", "~/a.md"), None);
}

#[test]
fn rel_inside_a_relative_path_counts_from_the_root() {
    assert_eq!(
        rel_inside("/r/app", "docs/a.md").as_deref(),
        Some("docs/a.md")
    );
    assert_eq!(rel_inside("/r/app", "../a.md"), None);
}

#[test]
fn doc_url_each_part_is_encoded_source_and_theme_go_in_the_query() {
    assert_eq!(
        doc_url("/view/t/w/", "my docs/a#1.md", false, None),
        "/view/t/w/my%20docs/a%231.md"
    );
    assert_eq!(
        doc_url("/view/t/w/", "a.md", true, Some("dark")),
        "/view/t/w/a.md?source=1&theme=dark"
    );
    assert_eq!(
        doc_url("/view/t/w/", "a.md", false, Some("evil")),
        "/view/t/w/a.md"
    );
}

#[test]
fn doc_links_finds_markdown_and_html_paths_with_their_columns() {
    let line = "  Wrote docs/plans/plan-1.md and /tmp/x/report.html.";
    assert_eq!(
        doc_links(line),
        vec![
            link(8, "docs/plans/plan-1.md"),
            link(33, "/tmp/x/report.html")
        ]
    );
}

#[test]
fn doc_links_a_path_in_quotes_in_brackets_or_with_a_line_number() {
    let paths: Vec<String> = doc_links("see \"README.md\" (docs/a.htm) x.md:12")
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(paths, vec!["README.md", "docs/a.htm", "x.md"]);
}

#[test]
fn doc_links_the_end_of_a_url_and_other_extensions_are_not_links() {
    assert_eq!(
        doc_links("https://example.com/a.html and notes.txt and a.mdx"),
        vec![]
    );
}
