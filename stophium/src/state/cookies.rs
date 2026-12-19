//! Cookies of a browser context, read and set through DevTools.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cdp::Connection;
use crate::failure::{Code, Failure, Result};

/// A cookie as DevTools reports and accepts it, and as state files keep it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    /// The cookie's name.
    pub name: String,
    /// Its value.
    pub value: String,
    /// The address it was set for, when setting one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The domain it belongs to, such as `.example.com` for every subdomain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// The path it applies under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Seconds since 1970; -1 or absent for a cookie that ends with the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
    /// Whether scripts cannot read it.
    #[serde(default)]
    pub http_only: bool,
    /// Whether it goes over HTTPS only.
    #[serde(default)]
    pub secure: bool,
    /// `Strict`, `Lax` or `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    /// The top-level site a partitioned cookie belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_key: Option<Value>,
}

impl Cookie {
    pub(crate) fn new(name: &str, value: &str) -> Self {
        let (name, value) = (name.to_owned(), value.to_owned());
        Self {
            name,
            value,
            ..Self::default()
        }
    }
}

/// Every cookie in the browser context `within`, the default one for `None`.
pub(crate) fn all(connection: &mut Connection, within: Option<&str>) -> Result<Vec<Cookie>> {
    let reply = call(connection, "getCookies", within, json!({}))?;
    parse(reply)
}

/// The cookies in a `Storage.getCookies` reply.
pub(crate) fn parse(mut reply: Value) -> Result<Vec<Cookie>> {
    let cookies = reply.get_mut("cookies").map_or_default(Value::take);
    let failed = |error: serde_json::Error| format!("Storage.getCookies: {error}");
    serde_json::from_value(cookies).map_err(|error| Failure::new(Code::Protocol, failed(error)))
}

pub(crate) fn put(connection: &mut Connection, within: Option<&str>, all: &[Cookie]) -> Result<()> {
    call(connection, "setCookies", within, json!({"cookies": all})).map(drop)
}

/// Calls `Storage.<method>` in the browser context `within`.
pub(crate) fn call(
    connection: &mut Connection,
    method: &str,
    within: Option<&str>,
    params: Value,
) -> Result<Value> {
    let mut params = params;
    if let (Some(id), Some(fields)) = (within, params.as_object_mut()) {
        fields.insert("browserContextId".to_owned(), id.into());
    }
    connection.call(&format!("Storage.{method}"), params, None)
}
