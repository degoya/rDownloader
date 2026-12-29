use super::*;

fn text(html: &str) -> String {
    read(html, None).text
}

#[test]
fn keeps_only_what_is_seen() {
    assert_eq!(
        text("<title>T</title><p>One\n <b>two</b></p><!-- x --><div>3 < 4</div>"),
        "one two\n3 < 4"
    );
    assert_eq!(
        text("<script>if (a<b) 'x'</script>A<style>p{}</style>"),
        "a"
    );
    assert_eq!(text("<img alt=\"a > software error\">ok"), "ok");
    assert_eq!(text("Can&#39;t &nbsp;can\u{2019}t"), "can't can't");
}

#[test]
fn names_are_kept_apart() {
    let page = read(
        "<i class='x tier-name'>\u{dc}nï <b>B</b>.rar</i> rest<i class=other>c</i>",
        Some("tier-name"),
    );
    assert_eq!(page.names, ["\u{fc}nï b .rar"]);
    assert_eq!(page.text, "rest c");
    assert!(!page.form);
    assert!(read("a<FORM method=post>b</form>", None).form);
    assert!(!read("<!-- <form> --><script>'<form>'</script>", None).form);
}

#[test]
fn broken_pages_do_not_panic() {
    assert_eq!(text(""), "");
    assert_eq!(text("<"), "<");
    assert_eq!(text("\u{e4}<div class=\"\u{f6}"), "\u{e4}");
    assert_eq!(text("a<p title='>b"), "a\nb");
    assert_eq!(text("a<!-- never closed"), "a");
    assert_eq!(text("a<script>never closed"), "a");
    assert_eq!(text("İ<\u{df}></>"), "i\u{307}<\u{df}>");
    for class in ["class=", "class=\"", "class=\u{e4}", "class='\u{e4}"] {
        let _ = read(&format!("<p {class}>x"), Some("tier-name"));
    }
}
