use super::markdown;

#[test]
fn converts_a_realistic_page() {
    let html = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Example &amp; Co</title>
  <style>body > p { color: red }</style>
  <script>if (a < b && c > d) { document.write("<p>no</p>"); }</script>
</head>
<body>
  <!-- not shown -->
  <nav><a href="/">Home</a> <a href='/docs'>Docs</a></nav>
  <h1>Welcome &amp; hello</h1>
  <p>Some <strong>bold</strong> and <em>italic</em> text with a
     <a href="https://example.com/?a=1&amp;b=2">link</a>, Z&#252;rich &#x263A; &quot;quoted&quot;.</p>
  <ul>
    <li>One
      <ul><li>Nested</li></ul>
    </li>
    <li>Two <code>code</code></li>
  </ul>
  <ol><li>First</li><li>Second</li></ol>
  <pre>fn main() {
    println!("hi");
}
</pre>
  <img src="/logo.png" alt="Logo"><img src="/pixel.gif">
  <table><tr><td>a</td><td>b</td><td>c</td></tr></table>
</body>
</html>"#;
    let expected = r#"[Home](/) [Docs](/docs)

# Welcome & hello

Some **bold** and _italic_ text with a [link](https://example.com/?a=1&b=2), Zürich ☺ "quoted".

- One
  - Nested
- Two `code`

1. First
2. Second

```
fn main() {
    println!("hi");
}
```

![Logo](/logo.png)

a | b | c
"#;
    assert_eq!(markdown(html), expected);
}

/// Messy HTML keeps its text; whitespace collapses and blank lines stay single; empty marks
/// and script links leave nothing; known entities decode and the rest stay; code keeps the
/// indentation of the list or quote it is in.
#[test]
fn edge_cases_keep_their_text() {
    let cases = [
        (
            "<P>One<p CLASS=x data-y='z'>Two <B>bold</B><UL><LI>a<LI class=b>b</UL> 1 < 2 and <3 <a href=/x>link <i>open",
            "One\n\nTwo **bold**\n\n- a\n- b\n\n1 < 2 and <3 [link _open_](/x)\n",
        ),
        ("1 <2 <b <a href=\"x", "1 <2 <b <a href=\"x\n"),
        (
            "<p>  a \n\t b  </p>\n\n\n<div><div><p>c</p></div></div><br><br><br><p>d&nbsp;&nbsp;e&nbsp;</p>\
             <blockquote><p>q1</p><p>q2</p></blockquote><hr><hr>x",
            "a b\n\nc\n\nd e\n\n> q1\n>\n> q2\n\n---\n\n---\n\nx\n",
        ),
        (" <p> </p><!-- gone -->\n", ""),
        (
            r#"<p><a href="javascript:void(0)">act</a></p><p><b></b><i> </i>x</p>
            <p><a href="/a"></a></p><p><a href="/b"><img src="i.png"></a></p>
            <p><a href="/c"><img src="c.png" alt="pic"></a></p>
            <p><a href="/d"><div>One</div><div>Two</div></a></p><p>go<a href="/e"></a>now</p>"#,
            "act\n\nx\n\n/a\n\n/b\n\n[![pic](c.png)](/c)\n\n[One](/d)\n\n[Two](/d)\n\ngo /e now\n",
        ),
        (
            "<p>&amp; &lt;b&gt; &#39;x&#39; &apos;y&apos; &copy; &#xZZ; &unknown &amp;lt;</p>",
            "& <b> 'x' 'y' &copy; &#xZZ; &unknown &lt;\n",
        ),
        (
            "<ul><li>a<pre>x\n  y</pre></li></ul><blockquote><pre>z</pre></blockquote>",
            "- a\n\n  ```\n  x\n    y\n  ```\n\n> ```\n> z\n> ```\n",
        ),
    ];
    for (html, expected) in cases {
        assert_eq!(markdown(html), expected, "{html}");
    }
}
