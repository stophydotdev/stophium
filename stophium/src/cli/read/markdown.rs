//! `read`: the page's main content, or one element's, as Markdown converted by stophy-parser,
//! the parser Stophy's API uses: links as their text, unless `--links` lists them.

use clap::Args;
use serde_json::{Value, json};
use stophy_parser::{Images, ParseOptions};

use super::plain::{matching, unlinked};
use crate::cdp::frame::Frame;
use crate::cdp::target::{self, Target};
use crate::cli::commands::Output;
use crate::failure::{Code, Failure, Result};

/// The most characters `read` prints unless told otherwise: a page's opening, or with
/// `--match` what mentions a term, without filling the agent's context with a whole article.
const READ_CHARS: usize = 4_000;

#[derive(Args)]
pub(crate) struct Read {
    /// Markdown, the one format `read` prints; it is the default.
    #[arg(long)]
    markdown: bool,
    /// Only the links in what it reads, each once, as Markdown list items with their addresses.
    #[arg(long)]
    links: bool,
    /// Only the blocks that mention this text, case ignored; of a long block such as a table,
    /// only its first line and the lines that mention it.
    #[arg(long = "match", value_name = "TEXT")]
    term: Option<String>,
    /// Read only this ref or CSS selector, instead of the main content.
    #[arg(long)]
    within: Option<String>,
    /// The most characters of Markdown; the rest are cut and counted.
    #[arg(long, default_value_t = READ_CHARS)]
    max_chars: usize,
}

/// Reads the frame's main content, without menus, headers, footers and ads, or the element
/// `--within` names, as Markdown with links as their text; `--links` lists the links with
/// their addresses, resolved against the page's.
pub(super) fn run(frame: &mut Frame, flags: &Read) -> Result<Output> {
    let info = frame.info()?;
    let url = info.get("url").and_then(Value::as_str).unwrap_or_default();
    let url = url.to_owned();
    let node = match &flags.within {
        Some(within) => {
            json!({"backendNodeId": target::find(frame, &Target::parse(within)?)?.node})
        }
        None => json!({"nodeId": frame.document()?}),
    };
    let outer = frame.call("DOM.getOuterHTML", node)?;
    let html = outer
        .get("outerHTML")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let parsed = convert(html, &url, flags.within.is_none())?;
    let title = parsed.metadata.title.clone().unwrap_or_default();
    let markdown = parsed.pages.iter().map(|page| page.markdown.trim());
    let markdown = markdown.collect::<Vec<_>>().join("\n\n");
    let links: Vec<Value> = parsed
        .links
        .iter()
        .map(|link| json!({"text": link.text, "url": link.url}))
        .collect();
    let body = if flags.links {
        let listed = parsed.links.iter();
        let listed = listed.map(|link| format!("- [{}]({})", link.text.trim(), link.url));
        listed.collect::<Vec<_>>().join("\n")
    } else {
        let plain = unlinked(&markdown);
        match &flags.term {
            Some(term) => matching(&plain, term),
            None => plain,
        }
    };
    let text = format!("page {title:?} {url}\n{}", cut(&body, flags.max_chars));
    let json = json!({"url": url, "title": title, "markdown": markdown, "links": links});
    Ok(Output::new(text, json))
}

/// `html` as stophy-parser reads a web page at `url`, its main content only when `main`.
pub(crate) fn convert(html: &str, url: &str, main: bool) -> Result<stophy_parser::Document> {
    let options = ParseOptions {
        content_type: Some("text/html; charset=utf-8".to_owned()),
        base_url: Some(url.to_owned()).filter(|url| !url.is_empty()),
        only_main_content: main,
        images: Images::Omit,
        ..ParseOptions::default()
    };
    stophy_parser::parse(html.as_bytes(), options)
        .map_err(|error| Failure::new(Code::Protocol, format!("could not read the page: {error}")))
}

/// The first `max_chars` characters of `text`, at the end of a line where one is near, and
/// how many more there were.
fn cut(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max_chars).collect();
    let kept = kept
        .rsplit_once('\n')
        .map_or(kept.as_str(), |(whole, _)| whole);
    let more = total - kept.chars().count();
    format!(
        "{kept}\n… {more} more characters cut: read --match a term, --within a part, or raise --max-chars"
    )
}

#[cfg(test)]
mod tests {
    use super::cut;
    use crate::cli::testing::{Session, run};

    #[test]
    fn read_prints_the_main_content_or_one_element_as_markdown_with_its_links() {
        let session = Session::open(concat!(
            "<title>News</title><nav><a href=https://site.test/home>Home</a></nav>",
            "<main><article><h1>Big story</h1><p>It <b>happened</b> today, as ",
            "<a href=https://site.test/source>the source</a> says.</p>",
            "<p>More words about the story follow here.</p></article></main>",
            "<footer><p id=fine>Fine print</p></footer>",
        ));
        let read = |words: &[&str]| run(&session.context, &[&["read"], words].concat()).unwrap();
        let page = read(&["--markdown"]).text;
        let (head, page) = page.split_once('\n').unwrap();
        assert!(head.starts_with("page \"News\" data:"), "{head}");
        assert!(page.contains("# Big story"), "{page}");
        assert!(page.contains("as the source says."), "{page}");
        assert!(
            !page.contains("Home") && !page.contains("Fine print"),
            "{page}"
        );
        let links = read(&["--links"]);
        assert!(
            links
                .text
                .ends_with("\n- [the source](https://site.test/source)"),
            "{}",
            links.text
        );
        assert_eq!(links.json["links"][0]["url"], "https://site.test/source");
        assert!(read(&["--within", "#fine"]).text.ends_with("\nFine print"));
        let matched = read(&["--match", "MORE WORDS"]).text;
        assert!(
            matched.ends_with("\nMore words about the story follow here."),
            "{matched}"
        );
    }

    #[test]
    fn long_markdown_is_cut_at_a_line_and_counted() {
        assert_eq!(cut("one\ntwo\nthree", 20), "one\ntwo\nthree");
        let cut = cut("one\ntwo\nthree", 9);
        assert!(
            cut.starts_with("one\ntwo\n… 6 more characters cut"),
            "{cut}"
        );
    }
}
