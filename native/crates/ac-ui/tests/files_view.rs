use ac_ui::files_view::*;
use serde_json::json;

fn f(p: &str, m: Option<i64>) -> DocFile {
    DocFile {
        path: p.into(),
        mtime: m,
    }
}

#[test]
fn filter_needs_every_word_in_any_order() {
    let l = [
        f("docs/Plan.md", None),
        f("a/b.html", None),
        f("docs/other.md", None),
    ];
    let r = filter_docs(&l, "  MD  docs ");
    assert_eq!(r.len(), 2);
    assert_eq!(filter_docs(&l, "plan docs").len(), 1);
    assert_eq!(filter_docs(&l, "").len(), 3);
    assert!(filter_docs(&l, "zzz").is_empty());
}

#[test]
fn sort_is_newest_first() {
    let mut l = vec![f("a", Some(1)), f("b", None), f("c", Some(9))];
    sort_newest(&mut l);
    let p: Vec<_> = l.iter().map(|x| x.path.as_str()).collect();
    assert_eq!(p, ["c", "a", "b"]);
}

#[test]
fn age_text() {
    let now = 10_000_000_000;
    assert_eq!(age(None, now), "");
    assert_eq!(age(Some(0), now), "");
    assert_eq!(age(Some(now - 5 * 60_000), now), "5 min");
    assert_eq!(age(Some(now + 5 * 60_000), now), "0 min");
    assert_eq!(age(Some(now - 3 * 3_600_000), now), "3 h");
    assert_eq!(age(Some(now - 47 * 3_600_000), now), "47 h");
    assert_eq!(age(Some(now - 48 * 3_600_000), now), "2 d");
}

#[test]
fn paths() {
    assert_eq!(safe_rel("a//b/./c.md").as_deref(), Some("a/b/c.md"));
    assert_eq!(safe_rel("a\\b.md").as_deref(), Some("a/b.md"));
    assert_eq!(safe_rel("../x.md"), None);
    assert_eq!(safe_rel(".env/x.md"), None);
    assert_eq!(safe_rel("c:/x.md"), None);
    assert_eq!(safe_rel(""), None);
    assert_eq!(
        rel_inside("/r/", "/r/docs/a.md").as_deref(),
        Some("docs/a.md")
    );
    assert_eq!(rel_inside("/r", "/other/a.md"), None);
    assert_eq!(rel_inside("/r", "/rx/a.md"), None);
    assert_eq!(rel_inside("/r", "~/a.md"), None);
    assert_eq!(rel_inside("/r", "docs/a.md").as_deref(), Some("docs/a.md"));
    assert!(is_markdown("A.MD") && is_markdown("a.markdown") && !is_markdown("a.html"));
}

#[test]
fn urls() {
    assert_eq!(
        doc_url("/view/t/w/", "a b/é.md", false, None),
        "/view/t/w/a%20b/%C3%A9.md"
    );
    assert_eq!(
        doc_url("/v/", "a.md", true, Some("dark")),
        "/v/a.md?source=1&theme=dark"
    );
    assert_eq!(doc_url("/v/", "a.md", false, Some("x")), "/v/a.md");
}

#[test]
fn terminal_doc_links() {
    let l = doc_links("see docs/a.md, and (README.md) then 'x/y.HTML'.");
    assert_eq!(
        l,
        [
            (4, "docs/a.md".to_string()),
            (20, "README.md".to_string()),
            (37, "x/y.HTML".to_string())
        ]
    );
    assert!(doc_links("https://example.com/a.html").is_empty());
    assert_eq!(doc_links("a.md.")[0].1, "a.md");
    assert!(doc_links("nothing here.txt").is_empty());
}

#[test]
fn links_of_a_file() {
    assert_eq!(
        resolve_link("a/b.md", "https://x.y/z"),
        Some(LinkTarget::Web("https://x.y/z".into()))
    );
    assert_eq!(
        resolve_link("a/b.md", "c.md#top"),
        Some(LinkTarget::Doc("a/c.md".into()))
    );
    assert_eq!(
        resolve_link("a/b.md", "../c.html"),
        Some(LinkTarget::Doc("c.html".into()))
    );
    assert_eq!(resolve_link("b.md", "../c.md"), None);
    assert_eq!(resolve_link("b.md", "img.png"), None);
    assert_eq!(resolve_link("b.md", "#x"), None);
}

#[test]
fn list_json() {
    let l = parse_list(&json!({"root":"/r","view":"/view/t/w/","truncated":true,
        "files":[{"path":"a.md","mtime":5.0},{"path":"b.html"}]}));
    assert_eq!(l.root, "/r");
    assert!(l.truncated);
    assert_eq!(l.files, [f("a.md", Some(5)), f("b.html", None)]);
    assert_eq!(
        parse_list(&json!({"error":"boom"})).error.as_deref(),
        Some("boom")
    );
}

fn sp(t: &str) -> Span {
    Span {
        text: t.into(),
        ..Span::default()
    }
}

#[test]
fn heading_and_inline_styles() {
    let b = parse_markdown("# Title\n\nA **b** *i* `c` ~~s~~ [l](http://x)\n");
    assert_eq!(b[0], Block::Heading(1, vec![sp("Title")]));
    let Block::Para(s) = &b[1] else { panic!() };
    assert_eq!(plain(s), "A b i c s l");
    assert!(s.iter().any(|x| x.text == "b" && x.bold));
    assert!(s.iter().any(|x| x.text == "i" && x.italic));
    assert!(s.iter().any(|x| x.text == "c" && x.code));
    assert!(s.iter().any(|x| x.text == "s" && x.strike));
    assert!(
        s.iter()
            .any(|x| x.text == "l" && x.link.as_deref() == Some("http://x"))
    );
}

#[test]
fn lists_and_tasks() {
    let b = parse_markdown("- one\n- two\n  - nested\n\n1. a\n2. b\n\n- [x] done\n- [ ] todo\n");
    let Block::List { start: None, items } = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].blocks[0], Block::Para(vec![sp("one")]));
    assert!(matches!(items[1].blocks[1], Block::List { .. }));
    assert!(matches!(&b[1], Block::List { start: Some(1), items } if items.len() == 2));
    let Block::List { items, .. } = &b[2] else {
        panic!()
    };
    assert_eq!(items[0].task, Some(true));
    assert_eq!(items[1].task, Some(false));
}

#[test]
fn quote_code_rule_mermaid() {
    let b = parse_markdown(
        "> quoted\n\n---\n\n```rust\nlet x = 1;\n```\n\n```mermaid\ngraph TD\n  A-->B\n```\n",
    );
    assert_eq!(b[0], Block::Quote(vec![Block::Para(vec![sp("quoted")])]));
    assert_eq!(b[1], Block::Rule);
    assert_eq!(
        b[2],
        Block::Code {
            lang: "rust".into(),
            text: "let x = 1;".into()
        }
    );
    assert_eq!(b[3], Block::Mermaid("graph TD\n  A-->B".into()));
}

#[test]
fn tables() {
    let b = parse_markdown("| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n");
    let Block::Table { head, rows } = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(head.len(), 2);
    assert_eq!(plain(&head[1]), "b");
    assert_eq!(rows.len(), 2);
    assert_eq!(plain(&rows[1][0]), "3");
}

#[test]
fn http_get_reads_the_body_and_the_status() {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for (i, s) in l.incoming().take(2).enumerate() {
            let mut s = s.unwrap();
            // Read up to the end of the head: the request can come in parts.
            let mut got = Vec::new();
            let mut b = [0u8; 1024];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut b).unwrap();
                assert!(n > 0, "the request ended before the head");
                got.extend_from_slice(&b[..n]);
            }
            let req = String::from_utf8_lossy(&got).to_string();
            assert!(req.starts_with("GET /view/t/w/a.md?source=1 HTTP/1.0"));
            let r = if i == 0 {
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n# hi\r\n\r\nbody"
            } else {
                "HTTP/1.1 404 Not Found\r\n\r\nno"
            };
            s.write_all(r.as_bytes()).unwrap();
        }
    });
    let ok = http_get(&base, "/view/t/w/a.md?source=1").unwrap();
    assert_eq!(String::from_utf8(ok).unwrap(), "# hi\r\n\r\nbody");
    assert_eq!(
        http_get(&base, "/view/t/w/a.md?source=1").unwrap_err(),
        "HTTP 404"
    );
}

#[test]
fn terminal_link_ranges_use_utf8_byte_offsets() {
    let text = "✓ docs/notes.md and docs/résumé.html";
    let links = doc_link_ranges(text);
    assert_eq!(links.len(), 2);
    for (range, path) in links {
        assert_eq!(&text[range], path);
    }
}
