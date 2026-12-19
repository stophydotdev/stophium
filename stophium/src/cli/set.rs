//! `set` and `highlight`: overrides for the session's tabs, kept in its record and applied
//! while commands run by [`crate::cli::overrides`].

mod devices;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

use crate::browser::tab;
use crate::cdp::Connection;
use crate::cdp::target::{self, Target};
use crate::cli::commands::{Context, Output};
use crate::cli::contexts;
use crate::cli::overrides::{Credentials, Highlight, header, site};
use crate::cli::scope::Scope;
use crate::failure::{Code, Failure, Result};

const METRICS: &str = "Emulation.setDeviceMetricsOverride";
const TOUCH: &str = "Emulation.setTouchEmulationEnabled";
const AGENT: &str = "Emulation.setUserAgentOverride";
const GEO: &str = "Emulation.setGeolocationOverride";
const GRANT: &str = "Browser.setPermission";
const NETWORK: &str = "Network.emulateNetworkConditions";
const HEADERS: &str = "Network.setExtraHTTPHeaders";
const MEDIA: &str = "Emulation.setEmulatedMedia";

/// What `set` overrides in every tab of the session's browser. Each holds while commands run;
/// between them the page sees the browser as it is, and an override that comes and goes can
/// show, such as a viewport the page sees resized.
#[derive(Subcommand)]
pub(crate) enum SetCommand {
    /// Emulate a viewport of this many CSS pixels, at a scale of device pixels per CSS pixel.
    /// A viewport that disagrees with the device's screen and window is a fingerprint tell:
    /// pages compare `innerWidth` with `outerWidth` and `screen.width`.
    Viewport {
        width: u32,
        height: u32,
        scale: Option<f64>,
        #[arg(long = "scale", value_name = "N", conflicts_with = "scale")]
        scale_flag: Option<f64>,
    },
    /// Emulate a phone or tablet: its viewport, scale, touch and, for one that runs Chrome,
    /// its user agent at this browser's version. One that runs Safari is refused: a page tells
    /// `WebKit` from Chromium. GPU, fonts and other traits stay this browser's own.
    Device { name: String },
    /// Report this location, and grant it to the site the tab shows, or to `--origin`.
    #[command(allow_negative_numbers = true)]
    Geo {
        latitude: f64,
        longitude: f64,
        /// How sure the location is, in meters.
        #[arg(long, default_value_t = 20.0)]
        accuracy: f64,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Take the network away from every tab, or give it back.
    Offline {
        #[arg(default_value = "on")]
        state: Toggle,
    },
    /// Send extra headers with every request: `name:value` pairs, or one JSON object. None
    /// clears them.
    Headers { headers: Vec<String> },
    /// Answer the HTTP login prompts of the site the tab shows, or of `--origin`, with this
    /// login; other sites' prompts are cancelled. A proxy's login goes in `--proxy`.
    Credentials {
        user: String,
        password: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Emulate media features and type; none clears them.
    Media { features: Vec<Media> },
    /// Forget every override `set` made.
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Toggle {
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Media {
    Dark,
    Light,
    ReducedMotion,
    Print,
    Screen,
}

/// What one `set` changed: its name, what to print, and each call it sets, or clears with
/// `None`.
type Changes = (&'static str, String, Vec<(&'static str, Option<Value>)>);

pub(crate) fn run(context: &Context, command: SetCommand) -> Result<Output> {
    let (mut record, mut connection) = contexts::session(context)?;
    let overrides = &mut record.carried.overrides;
    let (name, text, changes) = match command {
        SetCommand::Viewport {
            width,
            height,
            scale,
            scale_flag,
        } => {
            let scale = scale.or(scale_flag).unwrap_or(0.0);
            let metrics = json!({"width": width, "height": height, "deviceScaleFactor": scale,
                "mobile": false});
            let text = format!("viewport {width}x{height}");
            let changes = vec![(METRICS, Some(metrics)), (TOUCH, None), (AGENT, None)];
            ("viewport", text, changes)
        }
        SetCommand::Device { name } => devices::device(&mut connection, &name)?,
        SetCommand::Geo {
            latitude,
            longitude,
            accuracy,
            origin,
        } => {
            let origin = origin_for(context, &mut connection, origin)?;
            let at = json!({"latitude": latitude, "longitude": longitude, "accuracy": accuracy});
            let grant = json!({"permission": {"name": "geolocation"}, "setting": "granted",
                "origin": origin});
            let text = format!("location {latitude},{longitude}, granted to {origin}");
            ("geo", text, vec![(GEO, Some(at)), (GRANT, Some(grant))])
        }
        SetCommand::Offline { state } => {
            let offline = json!({"offline": true, "latency": 0, "downloadThroughput": -1,
                "uploadThroughput": -1});
            let on = state == Toggle::On;
            let text = if on { "offline" } else { "online" }.to_owned();
            ("offline", text, vec![(NETWORK, on.then_some(offline))])
        }
        SetCommand::Headers { headers } => {
            let headers = headers_of(&headers)?;
            let plural = if headers.len() == 1 { "" } else { "s" };
            let text = format!("{} extra header{plural}", headers.len());
            let set = (!headers.is_empty()).then(|| json!({"headers": headers}));
            ("headers", text, vec![(HEADERS, set)])
        }
        SetCommand::Credentials {
            user,
            password,
            origin,
        } => {
            let origin = origin_for(context, &mut connection, origin)?;
            let text = format!("credentials of {user} for {origin}, while commands run");
            let json = json!({"set": "credentials", "user": user, "origin": origin});
            overrides.credentials = Some(Credentials {
                origin,
                user,
                password,
            });
            context.store.save(&context.session, &record)?;
            return Ok(Output { text, json });
        }
        SetCommand::Media { features } => media(&features),
        SetCommand::Clear => {
            overrides.calls.clear();
            overrides.credentials = None;
            ("clear", "no overrides".to_owned(), Vec::new())
        }
    };
    let value = changes.first().and_then(|(_, params)| params.clone());
    for (method, params) in changes {
        match params {
            Some(params) => overrides.calls.insert(method.to_owned(), params),
            None => overrides.calls.remove(method),
        };
    }
    context.store.save(&context.session, &record)?;
    let text = format!("{text}, while commands run");
    Ok(Output {
        text,
        json: json!({"set": name, "value": value}),
    })
}

/// The site the tab shows, or `given`, as the origin credentials and a location are bound to.
fn origin_for(
    context: &Context,
    connection: &mut Connection,
    given: Option<String>,
) -> Result<String> {
    let url = if let Some(url) = given {
        url
    } else {
        let record = context.record()?.unwrap_or_default();
        let tabs = tab::list(connection, record.context_id.as_deref())?;
        tab::pick(&tabs, context.tab.as_deref(), record.tab.as_deref())?.url
    };
    site(&url)
}

/// Headers from `name:value` pairs, or from one JSON object of strings as agent-browser takes.
fn headers_of(given: &[String]) -> Result<BTreeMap<String, String>> {
    if let [object] = given
        && object.trim_start().starts_with('{')
    {
        return serde_json::from_str(object).map_err(|error| {
            Failure::new(
                Code::Usage,
                format!("headers must be a JSON object of strings: {error}"),
            )
        });
    }
    given.iter().map(|pair| header(pair)).collect()
}

/// The `Emulation.setEmulatedMedia` call for `features`; none clears it.
fn media(features: &[Media]) -> Changes {
    let feature = |name, value| json!({"name": name, "value": value});
    let mut media = "";
    let mut set = Vec::new();
    for each in features {
        match each {
            Media::Dark => set.push(feature("prefers-color-scheme", "dark")),
            Media::Light => set.push(feature("prefers-color-scheme", "light")),
            Media::ReducedMotion => set.push(feature("prefers-reduced-motion", "reduce")),
            Media::Print => media = "print",
            Media::Screen => media = "screen",
        }
    }
    let names: Vec<String> = features
        .iter()
        .map(|each| format!("{each:?}").to_lowercase())
        .collect();
    let text = format!("media {}", names.join(" "));
    let call = (!features.is_empty()).then(|| json!({"media": media, "features": set}));
    ("media", text.trim_end().to_owned(), vec![(MEDIA, call)])
}

/// Outlines the element with the Overlay domain, never with styles in the page, for
/// screenshots and headed debugging: from the next command on, while commands run. Without
/// an element, removes the outline.
pub(crate) fn highlight(context: &Context, target: Option<&str>) -> Result<Output> {
    let shown = target
        .map(|wanted| {
            let mut scope = Scope::open(context)?;
            let element = target::find(&mut scope.frame, &Target::parse(wanted)?)?;
            scope.save(context)?;
            Ok((
                Highlight {
                    target: scope.frame.place.target.clone(),
                    node: element.node,
                },
                element.name,
            ))
        })
        .transpose()?;
    let (mut record, _) = contexts::session(context)?;
    let name = shown.as_ref().map(|(_, name)| name.clone());
    record.carried.overrides.highlight = shown.map(|(highlight, _)| highlight);
    context.store.save(&context.session, &record)?;
    let text = name.as_ref().map_or_else(
        || "no outline".to_owned(),
        |name| format!("outlining {name} from the next command on, while commands run"),
    );
    Ok(Output {
        text,
        json: json!({"highlight": name}),
    })
}
