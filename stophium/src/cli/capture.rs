//! Capturing the page: `pdf`, `content` and screenshots with numbered marks.

mod marks;

use std::fs;
use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde_json::{Value, json};

use crate::browser::page;
use crate::browser::tab;
use crate::cdp::element::{self, Rect};
use crate::cdp::frame::Frame;
use crate::cdp::input::Point;
use crate::cdp::target::Element;
use crate::cli::commands::{Context, Output};
use crate::cli::scope::Scope;
use crate::cli::snapshot::{self, Labelled};
use crate::failure::{Failure, Result};

/// Commands that capture the page.
#[derive(Subcommand)]
pub(crate) enum CaptureCommand {
    /// Save the page as a PDF.
    Pdf { path: PathBuf },
    /// Print the page's HTML, or Markdown with --markdown.
    Content {
        #[arg(long)]
        markdown: bool,
    },
}

/// The PDF comes from the tab's own session; the HTML is the frame's as it is now, read
/// through the DOM domain without page script.
pub(crate) fn run(context: &Context, command: CaptureCommand) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let frame = &mut scope.frame;
    let output = match command {
        CaptureCommand::Pdf { path } => {
            let printed = frame.top_call("Page.printToPDF", json!({"printBackground": true}))?;
            let bytes = page::decode(&printed, "Page.printToPDF", "pdf")?;
            fs::write(&path, &bytes).map_err(|error| Failure::io(&path, error))?;
            Output {
                text: format!("{} ({} bytes)", path.display(), bytes.len()),
                json: json!({"path": path, "bytes": bytes.len()}),
            }
        }
        CaptureCommand::Content {
            markdown: as_markdown,
        } => {
            let document = frame.document()?;
            let outer = frame.call("DOM.getOuterHTML", json!({"nodeId": document}))?;
            let html = outer.get("outerHTML").and_then(Value::as_str);
            let html = html.unwrap_or_default();
            let (text, format) = if as_markdown {
                let url = frame.info()?;
                let url = url.get("url").and_then(Value::as_str).unwrap_or_default();
                let parsed = crate::cli::read::convert(html, url, false)?;
                let pages = parsed.pages.iter().map(|page| page.markdown.trim());
                (pages.collect::<Vec<_>>().join("\n\n"), "markdown")
            } else {
                (html.to_owned(), "html")
            };
            Output {
                json: json!({"content": text, "format": format}),
                text,
            }
        }
    };
    scope.save(context)?;
    Ok(output)
}

/// A screenshot with a numbered box on every element a snapshot gives a ref, drawn into the
/// image after capture so nothing is added to the page. Prints which number is which ref.
pub(crate) fn marked(context: &Context, path: &Path, full: bool) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let frame = &mut scope.frame;
    let attached = tab::attach(&mut frame.connection, &scope.tab)?;
    let view = frame.viewport_in(&attached.session)?;
    let placed = place(frame, view, full)?;
    let (png, width) = page::screenshot(&mut frame.connection, &attached, full)?;
    let width = width.unwrap_or(view.width);
    let pixels = png.get(16..20).and_then(|bytes| bytes.try_into().ok());
    let scale = pixels.map_or(1.0, |pixels| f64::from(u32::from_be_bytes(pixels)) / width);
    let boxes: Vec<_> = placed
        .iter()
        .map(|(number, rect, _)| (*number, *rect))
        .collect();
    let drawn = marks::draw(&png, &boxes, scale)?;
    fs::write(path, &drawn).map_err(|error| Failure::io(path, error))?;
    scope.save(context)?;
    let mut lines = vec![format!("{} ({} bytes)", path.display(), drawn.len())];
    let mut listed = Vec::new();
    for (
        number,
        _,
        Labelled {
            reference,
            role,
            name,
        },
    ) in placed
    {
        let shown = snapshot::unmistakable(&name);
        lines.push(format!("{number} {reference} {role} {shown}"));
        let reference = reference.to_string();
        listed.push(json!({"ref": reference, "role": role, "name": name, "number": number}));
    }
    Ok(Output {
        text: lines.join("\n"),
        json: json!({"path": path, "bytes": drawn.len(), "marks": listed}),
    })
}

/// Each element a snapshot gives a ref whose box shows in the screenshot, numbered from 1,
/// with its box in the screenshot's CSS pixels.
fn place(frame: &mut Frame, view: Rect, full: bool) -> Result<Vec<(usize, Rect, Labelled)>> {
    let (left, top) = if full { (view.x, view.y) } else { (0.0, 0.0) };
    let mut placed = Vec::new();
    let mut reached = None;
    for labelled in snapshot::take(frame, true, usize::MAX)?.refs {
        let (node, document) = (labelled.reference.node, labelled.reference.document);
        if reached != Some(document) {
            reached = frame.reach(document)?.then_some(document);
        }
        let name = labelled.reference.to_string();
        let found = match reached {
            Some(_) => element::border(frame, &Element { node, name })?,
            None => None,
        };
        let Some(rect) = found.filter(|rect| !rect.is_empty()) else {
            continue;
        };
        let corner = frame.in_tab(Point {
            x: rect.x,
            y: rect.y,
        })?;
        let (x, y) = (corner.x + left, corner.y + top);
        let inside = x < view.width && y < view.height;
        if full || (inside && x + rect.width > 0.0 && y + rect.height > 0.0) {
            placed.push((placed.len() + 1, Rect { x, y, ..rect }, labelled));
        }
    }
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use super::{CaptureCommand, marked, run};
    use crate::cli::testing::Session;

    #[test]
    fn pages_become_pdf_html_markdown_and_marked_screenshots() {
        let session = Session::open(
            "<title>Shop</title><h1>Shop</h1><p>Hello <b>you</b></p><a href=/a>Go</a> <button>Buy</button>",
        );
        let dir = std::env::temp_dir().join(format!(
            "stophium-capture-{}",
            crate::browser::identity::random_seed()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("page.pdf");
        run(&session.context, CaptureCommand::Pdf { path: pdf.clone() }).unwrap();
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
        let content = |markdown| run(&session.context, CaptureCommand::Content { markdown });
        let html = content(false).unwrap().text;
        assert!(html.contains("<h1>Shop</h1>"), "{html}");
        let markdown = content(true).unwrap().text;
        assert_eq!(markdown, "# Shop\n\nHello **you**\n\n[Go](data:/a)");

        let png = dir.join("marked.png");
        let shot = marked(&session.context, &png, false).unwrap();
        let legend: Vec<&str> = shot.text.lines().skip(1).collect();
        assert_eq!(legend.len(), 2, "{}", shot.text);
        assert!(
            legend[0].starts_with("1 @") && legend[0].ends_with("link Go"),
            "{}",
            legend[0]
        );
        assert_eq!(shot.json["marks"][1]["number"], 2);
        assert!(std::fs::read(&png).unwrap().starts_with(b"\x89PNG"));
        std::fs::remove_dir_all(dir).ok();
    }
}
