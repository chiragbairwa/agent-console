//! Port of `tests/viewer.test.ts`. The docpath tests are in `tests/docpath.rs`.
//! The `filterDocs` and `age` tests belong to `web/viewer.ts` and are not part of this module.

use ac_core::viewer::{
    DocResponse, VIEW_HEADERS, doc_response, list_local_docs, locale_cmp, markdown_page,
    read_local_doc,
};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn folder() -> TempDir {
    let t = tempfile::Builder::new()
        .prefix("ac-view-")
        .tempdir()
        .unwrap();
    let root = t.path();
    fs::create_dir(root.join("docs")).unwrap();
    fs::create_dir_all(root.join("node_modules").join("x")).unwrap();
    fs::create_dir(root.join(".hidden")).unwrap();
    fs::write(root.join("README.md"), "# Hi").unwrap();
    fs::write(root.join("docs").join("page.html"), "<p>x</p>").unwrap();
    fs::write(root.join("docs").join("notes.txt"), "no").unwrap();
    fs::write(root.join("node_modules").join("x").join("skip.md"), "no").unwrap();
    fs::write(root.join(".hidden").join("skip.md"), "no").unwrap();
    fs::write(root.join(".env"), "SECRET=1").unwrap();
    // Set the mtime of README.md to 1 second after the epoch.
    let f = fs::File::options()
        .write(true)
        .open(root.join("README.md"))
        .unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(1000))
        .unwrap();
    t
}

fn paths(l: &ac_core::viewer::DocList) -> Vec<&str> {
    l.files.iter().map(|f| f.path.as_str()).collect()
}

fn header<'a>(r: &'a DocResponse, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

mod list_local_docs_tests {
    use super::*;

    #[test]
    fn a_plain_folder_hidden_folders_and_node_modules_are_left_out_the_newest_file_comes_first() {
        let t = folder();
        let l = list_local_docs(t.path());
        assert_eq!(paths(&l), vec!["docs/page.html", "README.md"]);
        assert!(l.files[0].mtime.unwrap() > 1000.0);
    }

    #[test]
    fn a_git_repository_gitignore_applies_and_untracked_files_count() {
        let t = folder();
        let ok = Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(t.path())
            .status()
            .unwrap();
        assert!(ok.success());
        fs::write(t.path().join(".gitignore"), "docs/\n").unwrap();
        assert_eq!(paths(&list_local_docs(t.path())), vec!["README.md"]);
    }

    #[test]
    fn a_missing_folder_gives_an_error() {
        let l = list_local_docs(Path::new("/no/such/folder/x"));
        assert_eq!(l.error.as_deref(), Some("no such folder"));
    }
}

mod read_local_doc_tests {
    use super::*;

    #[test]
    fn reads_a_file_below_the_root() {
        let t = folder();
        let data = read_local_doc(t.path(), "README.md").unwrap();
        assert_eq!(String::from_utf8(data).unwrap(), "# Hi");
    }

    #[test]
    fn refuses_dot_dot_a_hidden_file_a_folder_and_a_symbolic_link_out_of_the_root() {
        let t = folder();
        let out = tempfile::Builder::new()
            .prefix("ac-out-")
            .tempdir()
            .unwrap();
        fs::write(out.path().join("secret.md"), "x").unwrap();
        // Ruling: a symbolic link needs a privilege on Windows, so the link part runs on Unix only.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(out.path().join("secret.md"), t.path().join("link.md"))
                .unwrap();
            assert!(read_local_doc(t.path(), "link.md").is_none());
        }
        assert!(read_local_doc(t.path(), "../x.md").is_none());
        assert!(read_local_doc(t.path(), ".env").is_none());
        assert!(read_local_doc(t.path(), "docs").is_none());
        assert!(read_local_doc(t.path(), "missing.md").is_none());
    }
}

mod markdown_page_and_doc_response {
    use super::*;

    #[test]
    fn renders_github_style_markdown_with_the_theme() {
        let html = markdown_page(
            "# Title\n\n| a |\n|---|\n| 1 |\n\n- [x] done",
            "a.md",
            Some("dark"),
        );
        assert!(html.contains("<html data-theme=\"dark\">"));
        assert!(html.contains("<table>"));
        assert!(html.contains("checked"));
        assert!(html.contains("<title>a.md</title>"));
        assert!(!html.contains("mermaid"));
    }

    #[test]
    fn a_mermaid_block_loads_mermaid_a_bad_theme_is_ignored() {
        let html = markdown_page("```mermaid\ngraph TD; A-->B\n```", "<x>.md", Some("evil"));
        assert!(html.contains("mermaid@11.4.1"));
        assert!(html.contains("<html><head>"));
        assert!(html.contains("<title>&lt;x&gt;.md</title>"));
    }

    #[test]
    fn every_response_has_the_sandbox_headers() {
        let csp = VIEW_HEADERS
            .iter()
            .find(|(k, _)| *k == "content-security-policy")
            .unwrap()
            .1;
        let md = doc_response("d/a.md", b"# A", false, None);
        assert_eq!(md.status, 200);
        assert_eq!(
            header(&md, "content-type"),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(header(&md, "content-security-policy"), Some(csp));
        assert!(
            String::from_utf8(md.body)
                .unwrap()
                .contains("<h1 id=\"a\">A</h1>")
        );
        let src = doc_response("d/a.md", b"# A", true, None);
        assert_eq!(
            header(&src, "content-type"),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(String::from_utf8(src.body).unwrap(), "# A");
        let html = doc_response("p.html", b"<b>x</b>", false, None);
        let ct = header(&html, "content-type").unwrap();
        assert!(ct == "text/html; charset=utf-8" || ct == "text/html;charset=utf-8");
        assert!(
            header(&html, "content-security-policy")
                .unwrap()
                .contains("sandbox")
        );
        assert_eq!(
            header(&doc_response("i.png", &[1], false, None), "content-type"),
            Some("image/png")
        );
    }

    #[test]
    fn the_view_headers_are_byte_for_byte() {
        assert_eq!(
            VIEW_HEADERS.to_vec(),
            vec![
                (
                    "content-security-policy",
                    "sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox allow-forms allow-modals allow-downloads"
                ),
                ("x-content-type-options", "nosniff"),
                ("cache-control", "no-store"),
                ("referrer-policy", "no-referrer"),
                ("access-control-allow-origin", "null"),
            ]
        );
    }
}

/// MD_OPTS has `autolinks: true`: a bare URL becomes a link, but not inside code.
#[test]
fn bare_urls_become_links_but_not_in_code() {
    let html = ac_core::viewer::markdown_page(
        "See https://example.com/a?b=1. And `https://x.io`",
        "t",
        None,
    );
    assert!(
        html.contains(r#"<a href="https://example.com/a?b=1">https://example.com/a?b=1</a>."#),
        "{html}"
    );
    assert!(html.contains("<code>https://x.io</code>"), "{html}");
}

/// Review #18: files with the same time sort like `localeCompare`, not by byte order.
#[test]
fn docs_with_the_same_time_sort_like_locale_compare() {
    let t = tempfile::tempdir().unwrap();
    let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    for name in ["b.md", "C.md", "a.md", "aa.md"] {
        let p = t.path().join(name);
        fs::write(&p, "x").unwrap();
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    let l = list_local_docs(t.path());
    let names: Vec<&str> = l.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(names, ["a.md", "aa.md", "b.md", "C.md"]);
    assert!(!l.truncated);
}

#[test]
fn locale_cmp_puts_case_second_and_lowercase_first() {
    use std::cmp::Ordering::*;
    assert_eq!(locale_cmp("a", "B"), Less);
    assert_eq!(locale_cmp("a", "A"), Less);
    assert_eq!(locale_cmp("Zeta", "alpha"), Greater);
    assert_eq!(locale_cmp("x", "x"), Equal);
}
