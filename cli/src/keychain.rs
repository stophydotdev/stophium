//! stophium's key in the OS keychain: the Secret Service on Linux, the login Keychain on
//! macOS. The key is stored as hex under service `stophium`, account `encryption-key`, and
//! no other keychain entry is ever read or written.

const SERVICE: &str = "stophium";
const ACCOUNT: &str = "encryption-key";

/// The stored key's hex, `Ok(None)` when there is none yet, or why no keychain answered.
pub(crate) fn get() -> Result<Option<String>, String> {
    native::get()
}

pub(crate) fn set(hex: &str) -> Result<(), String> {
    native::set(hex)
}

#[cfg(target_os = "linux")]
mod native {
    use std::collections::HashMap;
    use std::time::Duration;

    use dbus::Path;
    use dbus::arg::{PropMap, RefArg, Variant};
    use dbus::blocking::{Connection, Proxy};

    use super::{ACCOUNT, SERVICE};

    const BUS_NAME: &str = "org.freedesktop.secrets";
    const SECRETS: &str = "org.freedesktop.Secret";
    const TIMEOUT: Duration = Duration::from_secs(5);

    /// The Secret Service's `(session, parameters, value, content type)`.
    type Secret = (Path<'static>, Vec<u8>, Vec<u8>, String);

    fn attributes() -> HashMap<String, String> {
        HashMap::from([
            ("service".to_owned(), SERVICE.to_owned()),
            ("account".to_owned(), ACCOUNT.to_owned()),
        ])
    }

    /// The service's proxy and a session that passes secrets unencrypted over the local bus.
    fn service(bus: &Connection) -> Result<(Proxy<'_, &Connection>, Path<'static>), String> {
        let service = bus.with_proxy(BUS_NAME, "/org/freedesktop/secrets", TIMEOUT);
        let (_, session): (Variant<Box<dyn RefArg>>, Path<'static>) = service
            .method_call(
                format!("{SECRETS}.Service"),
                "OpenSession",
                ("plain", Variant("")),
            )
            .map_err(|error| error.to_string())?;
        Ok((service, session))
    }

    pub(super) fn get() -> Result<Option<String>, String> {
        let bus = Connection::new_session().map_err(|error| error.to_string())?;
        let (service, session) = service(&bus)?;
        let (unlocked, locked): (Vec<Path<'static>>, Vec<Path<'static>>) = service
            .method_call(format!("{SECRETS}.Service"), "SearchItems", (attributes(),))
            .map_err(|error| error.to_string())?;
        let Some(item) = unlocked.into_iter().next() else {
            let none_stored = locked.is_empty().then_some(None);
            return none_stored.ok_or_else(|| "the keychain is locked".to_owned());
        };
        let (secret,): (Secret,) = bus
            .with_proxy(BUS_NAME, item, TIMEOUT)
            .method_call(format!("{SECRETS}.Item"), "GetSecret", (session,))
            .map_err(|error| error.to_string())?;
        String::from_utf8(secret.2)
            .map(Some)
            .map_err(|_| "the stored key is not text".to_owned())
    }

    pub(super) fn set(hex: &str) -> Result<(), String> {
        let bus = Connection::new_session().map_err(|error| error.to_string())?;
        let (service, session) = service(&bus)?;
        let (collection,): (Path<'static>,) = service
            .method_call(format!("{SECRETS}.Service"), "ReadAlias", ("default",))
            .map_err(|error| error.to_string())?;
        if &*collection == "/" {
            return Err("the keychain has no default collection".to_owned());
        }
        let label: Box<dyn RefArg> = Box::new("stophium encryption key".to_owned());
        let attributes: Box<dyn RefArg> = Box::new(attributes());
        let properties: PropMap = HashMap::from([
            (format!("{SECRETS}.Item.Label"), Variant(label)),
            (format!("{SECRETS}.Item.Attributes"), Variant(attributes)),
        ]);
        let secret: Secret = (
            session,
            Vec::new(),
            hex.as_bytes().to_vec(),
            "text/plain".to_owned(),
        );
        let (_, prompt): (Path<'static>, Path<'static>) = bus
            .with_proxy(BUS_NAME, collection, TIMEOUT)
            .method_call(
                format!("{SECRETS}.Collection"),
                "CreateItem",
                (properties, secret, true),
            )
            .map_err(|error| error.to_string())?;
        if &*prompt == "/" {
            Ok(())
        } else {
            Err("the keychain is locked".to_owned())
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    use security_framework::passwords::{PasswordOptions, generic_password, set_generic_password};

    use super::{ACCOUNT, SERVICE};

    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25300;

    pub(super) fn get() -> Result<Option<String>, String> {
        match generic_password(PasswordOptions::new_generic_password(SERVICE, ACCOUNT)) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| "the stored key is not text".to_owned()),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(super) fn set(hex: &str) -> Result<(), String> {
        set_generic_password(SERVICE, ACCOUNT, hex.as_bytes()).map_err(|error| error.to_string())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod native {
    pub(super) fn get() -> Result<Option<String>, String> {
        Err("no OS keychain support on this system".to_owned())
    }

    pub(super) fn set(_: &str) -> Result<(), String> {
        Err("no OS keychain support on this system".to_owned())
    }
}
