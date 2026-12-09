//! The page's HTML as Markdown: a simple converter behind one function, so a better one can replace it.

mod lines;
mod tokens;

use lines::{Lines, Mark};
use tokens::{Attrs, Token, attr, tokenize};

const SKIPPED: [&str; 10] = [
    "head", "script", "style", "noscript", "template", "svg", "iframe", "canvas", "title", "select",
];
const BLOCKS: [&str; 15] = [
    "p", "div", "section", "article", "main", "header", "footer", "nav", "aside", "form", "table",
    "figure", "dl", "dt", "dd",
];

/// `html` as Markdown text: headings, paragraphs, links, lists, emphasis, code and images,
/// without scripts, styles or other markup.
pub(crate) fn markdown(html: &str) -> String {
    let mut converter = Converter::default();
    for token in &tokenize(html) {
        converter.token(token);
    }
    converter.finish()
}

#[derive(Default)]
struct Converter {
    lines: Lines,
    skip: Option<Skip>,
    code: Option<String>,
}

struct Skip {
    name: String,
    depth: usize,
}

impl Skip {
    fn start(token: &Token) -> Option<Self> {
        match token {
            Token::Open { name, .. } if SKIPPED.contains(&name.as_str()) => Some(Self {
                name: name.clone(),
                depth: 1,
            }),
            Token::Open { .. } | Token::Close(_) | Token::Text(_) => None,
        }
    }

    fn advance(&mut self, token: &Token) {
        match token {
            Token::Open { name, .. } if *name == self.name => self.depth += 1,
            Token::Open { name, .. } if self.name == "head" && name == "body" => self.depth = 0,
            Token::Close(name) if *name == self.name => self.depth = self.depth.saturating_sub(1),
            Token::Open { .. } | Token::Close(_) | Token::Text(_) => {}
        }
    }
}

impl Converter {
    fn finish(mut self) -> String {
        if let Some(code) = self.code.take() {
            self.lines.code_block(&code);
        }
        self.lines.finish()
    }

    fn token(&mut self, token: &Token) {
        if self.skipping(token) {
            return;
        }
        if let Some(code) = self.code.take() {
            return self.collect_code(code, token);
        }
        match token {
            Token::Text(text) => self.lines.text(text),
            Token::Open { name, attrs } => self.open(name, attrs),
            Token::Close(name) => self.close(name),
        }
    }

    fn skipping(&mut self, token: &Token) -> bool {
        let Some(skip) = &mut self.skip else {
            self.skip = Skip::start(token);
            return self.skip.is_some();
        };
        skip.advance(token);
        if skip.depth == 0 {
            self.skip = None;
        }
        true
    }

    fn collect_code(&mut self, mut code: String, token: &Token) {
        match token {
            Token::Text(text) => code.push_str(text),
            Token::Open { name, .. } if name == "br" => code.push('\n'),
            Token::Close(name) if name == "pre" => return self.lines.code_block(&code),
            Token::Open { .. } | Token::Close(_) => {}
        }
        self.code = Some(code);
    }

    fn open(&mut self, name: &str, attrs: &Attrs) {
        let lines = &mut self.lines;
        match name {
            "ul" => lines.open_list(false),
            "ol" => lines.open_list(true),
            "li" => lines.open_item(),
            "blockquote" => lines.open_quote(),
            "pre" => self.code = Some(String::new()),
            "hr" => lines.rule(),
            "br" => lines.line_break(),
            "tr" => lines.end_line(false),
            "td" | "th" => lines.cell(),
            "strong" | "b" => lines.open_span(name, Mark::Strong),
            "em" | "i" => lines.open_span(name, Mark::Emphasis),
            "code" => lines.open_span(name, Mark::Code),
            "a" => open_link(lines, attrs),
            "img" => image(lines, attrs),
            _ => match heading_level(name) {
                Some(level) => lines.open_heading(level),
                None => block(lines, name),
            },
        }
    }

    fn close(&mut self, name: &str) {
        let lines = &mut self.lines;
        match name {
            "ul" | "ol" => lines.close_list(),
            "li" => lines.close_item(),
            "blockquote" => lines.close_quote(),
            "tr" => lines.end_line(false),
            "strong" | "b" | "em" | "i" | "code" | "a" => lines.close_span(name),
            _ => match heading_level(name) {
                Some(_) => lines.close_heading(),
                None => block(lines, name),
            },
        }
    }
}

fn heading_level(name: &str) -> Option<usize> {
    let level = name.strip_prefix('h')?.parse().ok()?;
    (1..=6).contains(&level).then_some(level)
}

fn block(lines: &mut Lines, name: &str) {
    if BLOCKS.contains(&name) {
        lines.end_line(true);
    }
}

fn open_link(lines: &mut Lines, attrs: &Attrs) {
    let href = attr(attrs, "href").trim();
    let script = href
        .get(..11)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("javascript:"));
    if !href.is_empty() && !script {
        lines.open_span("a", Mark::Link(href.to_owned()));
    }
}

fn image(lines: &mut Lines, attrs: &Attrs) {
    let alt = attr(attrs, "alt")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let src = attr(attrs, "src").trim();
    if !alt.is_empty() && !src.is_empty() {
        lines.word(&format!("![{alt}]({src})"));
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn keeps_the_text_of_messy_html() {
        let html = "<P>One<p CLASS=x data-y='z'>Two <B>bold</B><UL><LI>a<LI class=b>b</UL> 1 < 2 and <3 \
                    <a href=/x>link <i>open";
        let expected = "One\n\nTwo **bold**\n\n- a\n- b\n\n1 < 2 and <3 [link _open_](/x)\n";
        assert_eq!(markdown(html), expected);
        assert_eq!(markdown("1 <2 <b <a href=\"x"), "1 <2 <b <a href=\"x\n");
    }

    #[test]
    fn collapses_whitespace_and_limits_blank_lines() {
        let html = "<p>  a \n\t b  </p>\n\n\n<div><div><p>c</p></div></div><br><br><br>\
                    <p>d&nbsp;&nbsp;e&nbsp;</p><blockquote><p>q1</p><p>q2</p></blockquote>\
                    <hr><hr>x";
        let expected = "a b\n\nc\n\nd e\n\n> q1\n>\n> q2\n\n---\n\n---\n\nx\n";
        let output = markdown(html);
        assert_eq!(output, expected);
        assert_eq!(markdown(" <p> </p><!-- gone -->\n"), "");
    }

    #[test]
    fn drops_empty_marks_and_script_links() {
        let html = r#"<p><a href="javascript:void(0)">act</a></p><p><b></b><i> </i>x</p>
            <p><a href="/a"></a></p><p><a href="/b"><img src="i.png"></a></p>
            <p><a href="/c"><img src="c.png" alt="pic"></a></p>
            <p><a href="/d"><div>One</div><div>Two</div></a></p><p>go<a href="/e"></a>now</p>"#;
        let expected =
            "act\n\nx\n\n/a\n\n/b\n\n[![pic](c.png)](/c)\n\n[One](/d)\n\n[Two](/d)\n\ngo /e now\n";
        assert_eq!(markdown(html), expected);
    }

    #[test]
    fn decodes_known_entities_and_keeps_the_rest() {
        let html =
            "<p>&amp; &lt;b&gt; &#39;x&#39; &apos;y&apos; &copy; &#xZZ; &unknown &amp;lt;</p>";
        assert_eq!(
            markdown(html),
            "& <b> 'x' 'y' &copy; &#xZZ; &unknown &lt;\n"
        );
    }

    #[test]
    fn indents_code_inside_lists_and_quotes() {
        let html = "<ul><li>a<pre>x\n  y</pre></li></ul><blockquote><pre>z</pre></blockquote>";
        let expected = "- a\n\n  ```\n  x\n    y\n  ```\n\n> ```\n> z\n> ```\n";
        assert_eq!(markdown(html), expected);
    }
}
