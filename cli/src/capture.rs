//! Capturing the page: `pdf`, `content` and screenshots with numbered marks.

use std::fs;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::{Context, Output};
use crate::element;
use crate::failure::{Code, Failure, Result};
use crate::frame::{Frame, Scope, Viewport};
use crate::input::Point;
use crate::markdown::markdown;
use crate::marks::{self, Mark};
use crate::page;
use crate::snapshot::{self, Labelled, Options};
use crate::tab::{self, field};
use crate::target::Element;

/// Commands that capture the page.
#[derive(Subcommand)]
pub(crate) enum CaptureCommand {
    /// Save the page as a PDF.
    Pdf { path: std::path::PathBuf },
    /// Print the page's HTML, or Markdown with --markdown.
    Content {
        #[arg(long)]
        markdown: bool,
    },
}

pub(crate) fn run(context: &Context, command: CaptureCommand) -> Result<Output> {
    match command {
        CaptureCommand::Pdf { path } => pdf(context, &path),
        CaptureCommand::Content { markdown } => content(context, markdown),
    }
}

fn pdf(context: &Context, path: &Path) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let attached = tab::attach(&mut scope.frame.connection, &scope.tab)?;
    let printed = scope.frame.connection.call(
        "Page.printToPDF",
        json!({"printBackground": true}),
        Some(&attached.session),
    )?;
    let bytes = STANDARD
        .decode(field(&printed, "/data", "Page.printToPDF")?)
        .map_err(|error| Failure::new(Code::Protocol, format!("pdf: {error}")))?;
    write(path, &bytes)?;
    scope.save(context)?;
    Ok(Output {
        text: format!("{} ({} bytes)", path.display(), bytes.len()),
        json: json!({"path": path, "bytes": bytes.len()}),
    })
}

/// The frame's HTML as it is now, read through the DOM domain without page script.
fn content(context: &Context, as_markdown: bool) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let document = scope.frame.document()?;
    let outer = scope
        .frame
        .call("DOM.getOuterHTML", json!({"nodeId": document}))?;
    let html = outer
        .get("outerHTML")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let text = if as_markdown {
        markdown(html).trim_end().to_owned()
    } else {
        html.to_owned()
    };
    scope.save(context)?;
    Ok(Output {
        json: json!({"content": text, "format": if as_markdown { "markdown" } else { "html" }}),
        text,
    })
}

/// A screenshot with a numbered box on every element a snapshot gives a ref, drawn into the
/// image after capture so nothing is added to the page. Prints which number is which ref.
pub(crate) fn marked(context: &Context, path: &Path, full: bool) -> Result<Output> {
    let mut scope = Scope::open(context)?;
    let everything = Options {
        interactive: true,
        max_chars: usize::MAX,
    };
    let refs = snapshot::take(&mut scope.frame, everything)?.refs;
    let view = scope.frame.top_viewport()?;
    let shift = if full {
        Point {
            x: view.left,
            y: view.top,
        }
    } else {
        Point { x: 0.0, y: 0.0 }
    };
    let mut placed = Vec::new();
    let mut reached = None;
    for labelled in &refs {
        let document = labelled.reference.document;
        if reached != Some(document) {
            reached = scope.frame.reach(document)?.then_some(document);
        }
        if reached != Some(document) {
            continue;
        }
        let mark = place(&mut scope.frame, labelled, placed.len() + 1, shift)?;
        if let Some(mark) = mark.filter(|mark| full || in_view(mark, view)) {
            placed.push((mark, labelled));
        }
    }
    let attached = tab::attach(&mut scope.frame.connection, &scope.tab)?;
    let png = page::screenshot(&mut scope.frame.connection, &attached, full)?;
    let width = if full {
        content_width(&mut scope.frame)?
    } else {
        view.width
    };
    let scale = png_width(&png).map_or(1.0, |pixels| pixels / width);
    let marks: Vec<Mark> = placed.iter().map(|(mark, _)| *mark).collect();
    let drawn = marks::draw(&png, &marks, scale)?;
    write(path, &drawn)?;
    scope.save(context)?;
    let lines: Vec<String> = placed
        .iter()
        .map(|(mark, labelled)| {
            format!(
                "{} {} {} {:?}",
                mark.number, labelled.reference, labelled.role, labelled.name
            )
        })
        .collect();
    let listed: Vec<Value> = placed
        .iter()
        .map(|(mark, labelled)| {
            let mut entry = labelled.json();
            if let Some(fields) = entry.as_object_mut() {
                fields.insert("number".to_owned(), mark.number.into());
            }
            entry
        })
        .collect();
    Ok(Output {
        text: format!(
            "{} ({} bytes)\n{}",
            path.display(),
            drawn.len(),
            lines.join("\n")
        ),
        json: json!({"path": path, "bytes": drawn.len(), "marks": listed}),
    })
}

/// The ref's box in the tab's viewport, moved by `shift`, as mark `number`; `None` when it
/// has no box.
fn place(
    frame: &mut Frame,
    labelled: &Labelled,
    number: usize,
    shift: Point,
) -> Result<Option<Mark>> {
    let element = Element {
        node: labelled.reference.node,
        name: labelled.reference.to_string(),
    };
    let Some(rect) = element::border(frame, &element)?.filter(|rect| !rect.is_empty()) else {
        return Ok(None);
    };
    let corner = frame.in_tab(Point {
        x: rect.x,
        y: rect.y,
    })?;
    Ok(Some(Mark {
        number,
        x: corner.x + shift.x,
        y: corner.y + shift.y,
        width: rect.width,
        height: rect.height,
    }))
}

fn in_view(mark: &Mark, view: Viewport) -> bool {
    mark.x < view.width
        && mark.y < view.height
        && mark.x + mark.width > 0.0
        && mark.y + mark.height > 0.0
}

/// The width of the whole page, which a full screenshot captures.
fn content_width(frame: &mut Frame) -> Result<f64> {
    let metrics = frame.top_call("Page.getLayoutMetrics", json!({}))?;
    metrics
        .pointer("/cssContentSize/width")
        .and_then(Value::as_f64)
        .ok_or_else(|| Failure::new(Code::Protocol, "Page.getLayoutMetrics returned no size"))
}

/// The width a PNG header gives, in pixels.
fn png_width(png: &[u8]) -> Option<f64> {
    let bytes: [u8; 4] = png.get(16..20)?.try_into().ok()?;
    Some(f64::from(u32::from_be_bytes(bytes)))
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes)
        .map_err(|error| Failure::new(Code::Io, format!("{}: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::{CaptureCommand, marked, run};
    use crate::testing::Session;

    #[test]
    fn pages_become_pdf_html_markdown_and_marked_screenshots() {
        let session = Session::open(
            "<title>Shop</title><h1>Shop</h1><p>Hello <b>you</b></p><a href=/a>Go</a> <button>Buy</button>",
        );
        let dir = std::env::temp_dir().join(format!(
            "stophium-capture-{}",
            crate::identity::random_seed()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("page.pdf");
        run(&session.context, CaptureCommand::Pdf { path: pdf.clone() }).unwrap();
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));

        let html = run(
            &session.context,
            CaptureCommand::Content { markdown: false },
        )
        .unwrap();
        assert!(html.text.contains("<h1>Shop</h1>"), "{}", html.text);
        let markdown = run(&session.context, CaptureCommand::Content { markdown: true }).unwrap();
        assert_eq!(markdown.text, "# Shop\n\nHello **you**\n\n[Go](/a) Buy");

        let png = dir.join("marked.png");
        let shot = marked(&session.context, &png, false).unwrap();
        let legend: Vec<&str> = shot.text.lines().skip(1).collect();
        assert_eq!(legend.len(), 2, "{}", shot.text);
        assert!(
            legend[0].starts_with("1 @e") && legend[0].ends_with("link \"Go\""),
            "{}",
            legend[0]
        );
        assert_eq!(shot.json["marks"][1]["number"], 2);
        assert!(std::fs::read(&png).unwrap().starts_with(b"\x89PNG"));
        std::fs::remove_dir_all(dir).ok();
    }
}
