use super::*;

const PATH: &str = "OEBPS/Text/ch1.xhtml";

fn parse(body: &str) -> Chapter {
    let html = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>T</title>
<style>p {{ color: red }}</style></head><body>{body}</body></html>"#
    );
    parse_chapter(&html, PATH)
}

fn block_text(block: &Block) -> String {
    block.spans.iter().map(|span| span.text.as_str()).collect()
}

fn texts(chapter: &Chapter) -> Vec<String> {
    chapter.blocks.iter().map(block_text).collect()
}

fn span(text: &str, style: Style) -> Span {
    Span {
        text: text.into(),
        style,
    }
}

fn item(marker: &str, depth: u8) -> BlockKind {
    BlockKind::ListItem {
        marker: marker.into(),
        depth,
    }
}

fn kinds(chapter: &Chapter) -> Vec<BlockKind> {
    chapter.blocks.iter().map(|b| b.kind.clone()).collect()
}

/// Every block starts where its text is in `Chapter::text`.
fn assert_consistent(chapter: &Chapter) {
    let chars: Vec<char> = chapter.text.chars().collect();
    let mut expected = String::new();
    for block in &chapter.blocks {
        let text = block_text(block);
        let at: String = chars
            .iter()
            .skip(block.start)
            .take(text.chars().count())
            .collect();
        assert_eq!(at, text);
        expected.push_str(&text);
        expected.push('\n');
    }
    assert_eq!(chapter.text, expected);
}

#[test]
fn style_flags() {
    let style = Style::BOLD.with(Style::ITALIC);
    assert!(style.contains(Style::BOLD) && style.contains(Style::ITALIC));
    assert!(!style.contains(Style::CODE));
    assert!(!style.is_empty() && Style::default().is_empty());
    assert_eq!(style.without(Style::BOLD), Style::ITALIC);
}

#[test]
fn whitespace_collapses_and_is_trimmed() {
    let chapter = parse("<p>  Hello \n\t  world\r\n </p>\n  <p>a <b> b </b> c</p>");
    assert_eq!(texts(&chapter), ["Hello world", "a b c"]);
    assert_eq!(
        chapter.blocks[1].spans,
        [
            span("a ", Style::default()),
            // The first space of a collapsed run is the one kept, as in browsers.
            span("b ", Style::BOLD),
            span("c", Style::default())
        ]
    );
    assert_eq!(chapter.text, "Hello world\na b c\n");
    // A non-breaking space is text, not collapsible whitespace.
    assert_eq!(texts(&parse("<p>a&#160; b</p>")), ["a\u{a0} b"]);
}

#[test]
fn headings_and_paragraphs() {
    let chapter = parse("<h1>One</h1><h3>Three</h3><p>Text</p><h6>Six</h6>");
    assert_eq!(
        kinds(&chapter),
        [
            BlockKind::Heading(1),
            BlockKind::Heading(3),
            BlockKind::Paragraph,
            BlockKind::Heading(6)
        ]
    );
    assert_eq!(texts(&chapter), ["One", "Three", "Text", "Six"]);
    assert_consistent(&chapter);
}

#[test]
fn mixed_styles_are_combined_and_merged() {
    let chapter = parse(
        "<p><b>a</b><strong>b</strong> <em>c</em><i>d</i> <b>x<i>y</i></b>\
         <span style=\"font-weight: 700\">w</span><b><span style=\"font-weight:normal\">n</span></b>\
         <span style='font-style:italic'>it</span></p>",
    );
    let bi = Style::BOLD.with(Style::ITALIC);
    assert_eq!(
        chapter.blocks[0].spans,
        [
            span("ab", Style::BOLD),
            span(" ", Style::default()),
            span("cd", Style::ITALIC),
            span(" ", Style::default()),
            span("x", Style::BOLD),
            span("y", bi),
            span("w", Style::BOLD),
            span("n", Style::default()),
            span("it", Style::ITALIC),
        ]
    );
}

#[test]
fn other_inline_styles() {
    let chapter = parse(
        "<p><u>u</u><s>s</s><code>c</code><kbd>k</kbd>x<sup>2</sup><sub>i</sub>\
         <cite>t</cite><del>d</del><ins>n</ins></p>",
    );
    assert_eq!(
        chapter.blocks[0].spans,
        [
            span("u", Style::UNDERLINE),
            span("s", Style::STRIKE),
            span("ck", Style::CODE),
            span("x", Style::default()),
            span("2", Style::SUPER),
            span("i", Style::SUB),
            span("t", Style::ITALIC),
            span("d", Style::STRIKE),
            span("n", Style::UNDERLINE),
        ]
    );
}

#[test]
fn br_inserts_newlines() {
    let chapter = parse("<p>line one <br/>\n   line two<br/><br/>stanza<br/></p><p><br/>x</p>");
    assert_eq!(texts(&chapter), ["line one\nline two\n\nstanza", "x"]);
    assert_consistent(&chapter);
}

#[test]
fn lists() {
    let chapter = parse(
        "<ul><li>one</li><li>two
            <ol start=\"4\"><li>four</li><li value=\"10\">ten</li><li>eleven</li></ol>
            tail</li></ul>
         <ol><li><p>first</p><p>second</p></li><li>next</li></ol>
         <ol reversed=\"\"><li>b</li><li>a</li></ol>",
    );
    assert_eq!(
        kinds(&chapter),
        [
            item("•", 0),
            item("•", 0),
            item("4.", 1),
            item("10.", 1),
            item("11.", 1),
            item("", 0),
            item("1.", 0),
            item("", 0),
            item("2.", 0),
            item("2.", 0),
            item("1.", 0),
        ]
    );
    assert_eq!(
        texts(&chapter),
        [
            "one", "two", "four", "ten", "eleven", "tail", "first", "second", "next", "b", "a"
        ]
    );
}

#[test]
fn nested_list_without_own_text_keeps_outer_marker() {
    let chapter = parse("<ol><li><ul><li>inner</li></ul>outer</li></ol>");
    assert_eq!(kinds(&chapter), [item("•", 1), item("1.", 0)]);
}

#[test]
fn blockquote_depth() {
    let chapter = parse(
        "<blockquote><p>a</p><blockquote>b<h2>h</h2></blockquote><p>c</p></blockquote><p>d</p>",
    );
    assert_eq!(
        kinds(&chapter),
        [
            BlockKind::Quote { depth: 1 },
            BlockKind::Quote { depth: 2 },
            BlockKind::Heading(2),
            BlockKind::Quote { depth: 1 },
            BlockKind::Paragraph
        ]
    );
    assert_eq!(texts(&chapter), ["a", "b", "h", "c", "d"]);
}

#[test]
fn pre_keeps_whitespace() {
    let chapter = parse(
        "<pre>\n  line 1\n\n    line\t2\n</pre>\
         <pre><code>\nfn main() {}</code></pre><pre>\n\nafter blank</pre>",
    );
    assert_eq!(
        kinds(&chapter),
        [
            BlockKind::Preformatted,
            BlockKind::Preformatted,
            BlockKind::Preformatted
        ]
    );
    assert_eq!(
        texts(&chapter),
        ["  line 1\n\n    line\t2\n", "fn main() {}", "\nafter blank"]
    );
    assert_eq!(chapter.blocks[1].spans, [span("fn main() {}", Style::CODE)]);
    assert_consistent(&chapter);
}

#[test]
fn table_rows_are_linearised() {
    let chapter = parse(
        "<table><caption>Cap</caption>
           <thead><tr><th>Name</th><th>Age</th></tr></thead>
           <tbody><tr><td> Ann </td><td><p>31</p><p>years</p></td></tr>
                  <tr><td></td><td>only</td></tr></tbody></table>",
    );
    assert_eq!(
        texts(&chapter),
        ["Cap", "Name · Age", "Ann · 31 years", "only"]
    );
    assert!(kinds(&chapter).iter().all(|k| *k == BlockKind::Paragraph));
}

#[test]
fn image_splits_paragraph() {
    let chapter = parse(
        "<p>before <img src=\"../Images/a%20b.png\" alt=\"\"/> after</p>\
         <p>x <img src=\"http://example.com/remote.png\"/> y</p>\
         <div><svg xmlns:xlink=\"http://www.w3.org/1999/xlink\"><title>no</title>\
         <image xlink:href=\"../Images/c.jpg\"/></svg></div>",
    );
    assert_eq!(
        kinds(&chapter),
        [
            BlockKind::Paragraph,
            BlockKind::Image {
                path: "OEBPS/Images/a b.png".into()
            },
            BlockKind::Paragraph,
            BlockKind::Paragraph,
            BlockKind::Image {
                path: "OEBPS/Images/c.jpg".into()
            },
        ]
    );
    assert_eq!(texts(&chapter), ["before", "", "after", "x y", ""]);
    assert_eq!(chapter.text, "before\n\nafter\nx y\n\n");
    assert_consistent(&chapter);
}

#[test]
fn horizontal_rule() {
    let chapter = parse("<p>a</p><hr/><p>b</p>");
    assert_eq!(
        kinds(&chapter),
        [BlockKind::Paragraph, BlockKind::Rule, BlockKind::Paragraph]
    );
    assert_eq!(chapter.text, "a\n\nb\n");
    assert_eq!(chapter.blocks[1].start, 2);
    assert_eq!(chapter.blocks[2].start, 3);
}

#[test]
fn hidden_and_non_content_elements_are_skipped() {
    let chapter = parse(
        "<p style=\"color: red; DISPLAY : None\">x</p><div hidden=\"\">y</div>\
         <script>var z = '<p>z</p>';</script><style>p {}</style><template><p>t</p></template>\
         <p>ok<span style=\"display:none !important\">no</span></p>",
    );
    assert_eq!(texts(&chapter), ["ok"]);
}

#[test]
fn xhtml_self_closing_tags_do_not_swallow_content() {
    let html = r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title/>
        <script type="text/javascript" src="x.js"/></head>
        <body><p>One<a id="p7"/> two</p><div/><p>Three</p></body></html>"#;
    let chapter = parse_chapter(html, PATH);
    assert_eq!(texts(&chapter), ["One two", "Three"]);
    // An empty element points at the next visible character.
    assert_eq!(chapter.anchors["p7"], 4);
}

#[test]
fn alignment_from_attribute_style_and_ancestors() {
    let chapter = parse(
        "<p align=\"center\">c</p><p style=\"text-align: right\">r</p>\
         <div style=\"TEXT-ALIGN:end\"><p>inherited</p><p style=\"text-align:left\">left</p>\
         <img src=\"i.png\"/></div><center><p>old</p></center>\
         <p>plain <span style=\"text-align:center\">inline</span></p>",
    );
    let aligns: Vec<Align> = chapter.blocks.iter().map(|b| b.align).collect();
    assert_eq!(
        aligns,
        [
            Align::Center,
            Align::End,
            Align::End,
            Align::Start,
            Align::End,
            Align::Center,
            Align::Start
        ]
    );
}

#[test]
fn anchors_point_at_content_start() {
    let chapter = parse(
        "<section id=\"sec\"><h2 id=\"h\">Title</h2>\
         <p id=\"p1\">Hello <span id=\"mid\">world</span> again<a id=\"end\"></a></p>\
         <p id=\"h\">dup</p><div id=\"fig\"><img src=\"f.png\"/></div><p id=\"empty\"> </p></section>",
    );
    assert_eq!(chapter.text, "Title\nHello world again\ndup\n\n");
    let anchor = |id: &str| chapter.anchors.get(id).copied();
    assert_eq!(anchor("sec"), Some(0));
    assert_eq!(anchor("h"), Some(0));
    assert_eq!(anchor("p1"), Some(6));
    assert_eq!(anchor("mid"), Some(12));
    // No content follows inside its paragraph: the next block's start.
    assert_eq!(anchor("end"), Some(24));
    assert_eq!(anchor("fig"), Some(28));
    assert_eq!(anchor("empty"), Some(29));
    assert_eq!(chapter.anchors.len(), 7);
}

#[test]
fn anchor_in_dropped_block_moves_to_next_block() {
    let chapter = parse("<p>a</p><p id=\"spacer\">&#160;<b id=\"in\">&#160;</b></p><p>next</p>");
    assert_eq!(texts(&chapter), ["a", "next"]);
    assert_eq!(chapter.anchors["spacer"], 2);
    assert_eq!(chapter.anchors["in"], 2);
}

#[test]
fn offsets_count_chars_not_bytes() {
    let chapter = parse("<p>Été à la plage</p><p id=\"b\">Ça <i id=\"i\">va</i></p>");
    assert_eq!(chapter.blocks[1].start, 15);
    assert_eq!(chapter.anchors["b"], 15);
    assert_eq!(chapter.anchors["i"], 18);
    let from_i: String = chapter.text.chars().skip(chapter.anchors["i"]).collect();
    assert_eq!(from_i, "va\n");
    assert_consistent(&chapter);
}

#[test]
fn malformed_input_does_not_panic() {
    let inputs = [
        "",
        "plain text only",
        "<p><b>unclosed <i>tags</p></b><table><tr><td>cell</table><<<>>> &bogus; </div></span>",
        "<img src=\"\"><img><svg><image/></svg><ol start=\"abc\"><li value=\"-9223372036854775808\">x<li>y",
        "<pre><pre></pre>\n<br><td>stray</td><li>orphan</li><blockquote><hr><hr>",
        "<a id=\"\"><a id=\"x\"/><p id=\"x\"/>\u{0}\u{FEFF}<p attr=\"unterminated>",
        "<div style=\";;:;display:;:none\">s</div><p style=\"font-weight:99999999999\">w</p>",
        "<table><tr><td><table><tr><td>a</td><td><img src=\"i.png\"></td></tr></table></td><td>b</td></tr></table>",
    ];
    for input in inputs {
        let chapter = parse_chapter(input, PATH);
        assert_consistent(&chapter);
        assert!(
            chapter
                .anchors
                .values()
                .all(|&offset| offset <= chapter.text.chars().count())
        );
    }
}

#[test]
fn deep_nesting_does_not_overflow() {
    let depth = 5_000;
    let html = format!(
        "{}deep{}<ul>{}<li>x{}",
        "<div><span>".repeat(depth),
        "</span></div>".repeat(depth),
        "<li><ul>".repeat(300),
        "</ul></li>".repeat(300)
    );
    let chapter = parse_chapter(&html, PATH);
    assert_eq!(texts(&chapter).first().map(String::as_str), Some("deep"));
    assert_consistent(&chapter);
}
