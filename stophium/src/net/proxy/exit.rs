//! Matching the browser to its proxy's exit: time zone, language and WebRTC address.

use std::fs::{self, DirBuilder};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::IpAddr;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::Upstream;
use crate::browser::identity::Identity;
use crate::failure::{Code, Failure, Result};

/// `GeoJS` answers with the IANA time zone and ISO country of the address that asks. It is
/// free, needs no key, sets no rate limit and serves only HTTPS, so the proxy can neither
/// read nor change the answer.
const GEOJS: &str = "https://get.geojs.io/v1/ip/geo.json";

/// How long an exit is reused for the same proxy and login. Rotating proxies keep a sticky
/// exit about this long, and usually name the session in the user name.
const REUSE_FOR: Duration = Duration::from_mins(30);

/// The language most browsers use in each country, by ISO 3166 code. Others use English.
const LANGUAGES: &str = "\
    AE:ar AL:sq AM:hy AR:es AT:de AZ:az BD:bn BE:nl BG:bg BH:ar BO:es BR:pt BY:ru \
    CH:de CL:es CN:zh CO:es CR:es CY:el CZ:cs DE:de DK:da DO:es DZ:ar EC:es EE:et EG:ar \
    ES:es FI:fi FR:fr GE:ka GR:el GT:es HK:zh HN:es HR:hr HU:hu ID:id IL:he IQ:ar IR:fa \
    IS:is IT:it JO:ar JP:ja KR:ko KW:ar KZ:ru LB:ar LT:lt LU:fr LV:lv MA:fr MD:ro MK:mk \
    MX:es MY:ms NI:es NL:nl NO:nb PA:es PE:es PL:pl PR:es PT:pt PY:es QA:ar RO:ro RS:sr \
    RU:ru SA:ar SE:sv SI:sl SK:sk SV:es TH:th TN:ar TR:tr TW:zh UA:uk UY:es UZ:uz VE:es \
    VN:vi";

/// Where the proxy's traffic reaches the internet, as `GeoJS` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Exit {
    pub(crate) ip: IpAddr,
    pub(crate) timezone: String,
    pub(crate) country_code: String,
}

/// Where exits are looked up and kept.
pub(crate) struct Lookup {
    pub(crate) endpoint: String,
    pub(crate) cache: Option<PathBuf>,
}

impl Lookup {
    /// `GeoJS`, with answers kept in the stophium cache folder.
    pub(crate) fn geojs() -> Self {
        let cache = crate::home::cache().ok().map(|root| root.join("exits"));
        Self {
            endpoint: GEOJS.to_owned(),
            cache,
        }
    }

    /// Fills the time zone, locale and WebRTC address the caller left out from the exit of
    /// `proxy`.
    pub(crate) fn match_identity(&self, proxy: &Upstream, identity: &mut Identity) -> Result<()> {
        let set = [&identity.timezone, &identity.locale, &identity.webrtc_ip];
        if set.iter().all(|field| field.is_some()) {
            return Ok(());
        }
        let exit = self.exit(proxy)?;
        identity
            .locale
            .get_or_insert_with(|| locale(&exit.country_code));
        identity
            .webrtc_ip
            .get_or_insert_with(|| exit.ip.to_string());
        identity.timezone.get_or_insert(exit.timezone);
        Ok(())
    }

    /// The exit of `proxy`: one kept for it within [`REUSE_FOR`], else one request through the
    /// proxy itself. The kept file is named by a hash of everything that picks the exit; the
    /// password goes in only as part of that hash, so a wrong one finds no kept exit and fails
    /// its own lookup. The folder is private to the user, and a lookup that cannot be kept is
    /// only repeated next time.
    pub(crate) fn exit(&self, proxy: &Upstream) -> Result<Exit> {
        let mut hasher = DefaultHasher::new();
        let login = proxy
            .login
            .as_ref()
            .map(|login| (&login.user, &login.password));
        (&self.endpoint, proxy.scheme, &proxy.host, proxy.port, login).hash(&mut hasher);
        let key = hasher.finish();
        let kept = (self.cache.as_ref()).map(|dir| dir.join(format!("{key:016x}.json")));
        if let Some(exit) = kept.as_deref().and_then(recent) {
            return Ok(exit);
        }
        let exit = self.look_up(proxy)?;
        if let Some(path) = kept
            && let (Some(dir), Ok(text)) = (path.parent(), serde_json::to_string(&exit))
        {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .ok();
            fs::write(path, text).ok();
        }
        Ok(exit)
    }

    fn look_up(&self, proxy: &Upstream) -> Result<Exit> {
        let failed = |error: &dyn std::fmt::Display| {
            let message = format!("exit lookup through {}: {error}", proxy.server());
            Failure::new(Code::Proxy, message)
        };
        let client = proxy
            .client()
            .map_err(|error| Failure::new(Code::Usage, error))?;
        let body = super::agent(Some(client), Duration::from_secs(20))
            .get(&self.endpoint)
            .call()
            .and_then(|mut reply| reply.body_mut().read_to_string())
            .map_err(|error| failed(&error))?;
        let exit: Exit = serde_json::from_str(&body).map_err(|error| failed(&error))?;
        let zone = exit.timezone.split('/').all(|part| {
            let named = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+');
            !part.is_empty() && part.chars().all(named)
        });
        let country = exit.country_code.len() == 2
            && exit.country_code.chars().all(|c| c.is_ascii_uppercase());
        if zone && country {
            Ok(exit)
        } else {
            Err(failed(&"the answer has no usable time zone and country"))
        }
    }
}

/// The time zone of each country's capital, the one a context with an exit in that country
/// shows unless told otherwise: a country with several zones gets one of them.
const ZONES: &str = "\
    AE:Asia/Dubai AL:Europe/Tirane AM:Asia/Yerevan AR:America/Argentina/Buenos_Aires \
    AT:Europe/Vienna AU:Australia/Sydney AZ:Asia/Baku BD:Asia/Dhaka BE:Europe/Brussels \
    BG:Europe/Sofia BH:Asia/Bahrain BO:America/La_Paz BR:America/Sao_Paulo BY:Europe/Minsk \
    CA:America/Toronto CH:Europe/Zurich CL:America/Santiago CN:Asia/Shanghai \
    CO:America/Bogota CR:America/Costa_Rica CY:Asia/Nicosia CZ:Europe/Prague DE:Europe/Berlin \
    DK:Europe/Copenhagen DO:America/Santo_Domingo DZ:Africa/Algiers EC:America/Guayaquil \
    EE:Europe/Tallinn EG:Africa/Cairo ES:Europe/Madrid FI:Europe/Helsinki FR:Europe/Paris \
    GB:Europe/London GE:Asia/Tbilisi GR:Europe/Athens GT:America/Guatemala HK:Asia/Hong_Kong \
    HN:America/Tegucigalpa HR:Europe/Zagreb HU:Europe/Budapest ID:Asia/Jakarta \
    IE:Europe/Dublin IL:Asia/Jerusalem IN:Asia/Kolkata IQ:Asia/Baghdad IR:Asia/Tehran \
    IS:Atlantic/Reykjavik IT:Europe/Rome JO:Asia/Amman JP:Asia/Tokyo KE:Africa/Nairobi \
    KR:Asia/Seoul KW:Asia/Kuwait KZ:Asia/Almaty LB:Asia/Beirut LT:Europe/Vilnius \
    LU:Europe/Luxembourg LV:Europe/Riga MA:Africa/Casablanca MD:Europe/Chisinau \
    MK:Europe/Skopje MX:America/Mexico_City MY:Asia/Kuala_Lumpur NG:Africa/Lagos \
    NI:America/Managua NL:Europe/Amsterdam NO:Europe/Oslo NZ:Pacific/Auckland \
    PA:America/Panama PE:America/Lima PH:Asia/Manila PK:Asia/Karachi PL:Europe/Warsaw \
    PR:America/Puerto_Rico PT:Europe/Lisbon PY:America/Asuncion QA:Asia/Qatar \
    RO:Europe/Bucharest RS:Europe/Belgrade RU:Europe/Moscow SA:Asia/Riyadh \
    SE:Europe/Stockholm SG:Asia/Singapore SI:Europe/Ljubljana SK:Europe/Bratislava \
    SV:America/El_Salvador TH:Asia/Bangkok TN:Africa/Tunis TR:Europe/Istanbul TW:Asia/Taipei \
    UA:Europe/Kyiv US:America/New_York UY:America/Montevideo UZ:Asia/Tashkent \
    VE:America/Caracas VN:Asia/Ho_Chi_Minh ZA:Africa/Johannesburg";

/// The browser locale for a country, such as `de-AT`.
pub(crate) fn locale(country: &str) -> String {
    let language = LANGUAGES
        .split_whitespace()
        .find_map(|pair| pair.strip_prefix(country)?.strip_prefix(':'));
    format!("{}-{country}", language.unwrap_or("en"))
}

/// The time zone [`ZONES`] gives `country`, such as `Europe/Berlin` for `DE`.
pub(crate) fn timezone(country: &str) -> Option<&'static str> {
    ZONES
        .split_whitespace()
        .find_map(|pair| pair.strip_prefix(country)?.strip_prefix(':'))
}

fn recent(path: &Path) -> Option<Exit> {
    let age = fs::metadata(path).ok()?.modified().ok()?.elapsed().ok()?;
    let text = fs::read(path).ok().filter(|_| age <= REUSE_FOR)?;
    serde_json::from_slice(&text).ok()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use crate::browser::identity::{Identity, random_seed};
    use crate::failure::Code;
    use crate::fakes::{Origin, PASSWORD, Proxy, USER, fake_lookup};
    use crate::net::proxy::Upstream;

    fn cache() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("stophium-exits-{:016x}", random_seed()))
    }

    #[test]
    fn the_exit_is_looked_up_through_the_proxy_once_and_fills_only_what_is_missing() {
        let (origin, cache) = (Origin::start(), cache());
        for proxy in [Proxy::http(origin.address), Proxy::socks5(origin.address)] {
            let upstream = Upstream::parse(&proxy.url(USER, PASSWORD)).unwrap();
            let paris = Some("Europe/Paris".to_owned());
            let mut identity = Identity {
                timezone: paris.clone(),
                ..Identity::default()
            };
            let lookup = fake_lookup(Some(cache.clone()));
            lookup.match_identity(&upstream, &mut identity).unwrap();
            assert_eq!(identity.timezone, paris);
            assert_eq!(identity.locale.as_deref(), Some("ja-JP"));
            assert_eq!(identity.webrtc_ip.as_deref(), Some("203.0.113.9"));
            assert_eq!(proxy.targets(), ["geo.test:80"]);
            lookup.exit(&upstream).unwrap();
            assert_eq!(proxy.targets().len(), 1, "the second lookup is kept");
        }
        let request = "GET /geo.json HTTP/1.1\r\nhost: geo.test\r\n\r\n";
        assert_eq!(origin.requests(), [request; 2]);
        std::fs::remove_dir_all(cache).unwrap();
    }

    #[test]
    fn a_wrong_password_is_a_proxy_failure_that_keeps_the_password_out_even_with_a_warm_cache() {
        let (origin, cache) = (Origin::start(), cache());
        for proxy in [Proxy::http(origin.address), Proxy::socks5(origin.address)] {
            let lookup = fake_lookup(Some(cache.clone()));
            let right = Upstream::parse(&proxy.url(USER, PASSWORD)).unwrap();
            let wrong = Upstream::parse(&proxy.url(USER, "secret")).unwrap();
            let cold = lookup.exit(&wrong).unwrap_err();
            lookup.exit(&right).unwrap();
            let warm = lookup.exit(&wrong).unwrap_err();
            assert_eq!([cold.code, warm.code], [Code::Proxy; 2]);
            let leaked = [&cold, &warm]
                .iter()
                .any(|failure| failure.message.contains("secret"));
            assert!(!leaked, "{}", cold.message);
            assert_eq!(lookup.exit(&right).unwrap().timezone, "Asia/Tokyo");
            assert_eq!(proxy.targets().len(), 1, "the right login stays kept");
        }
        let kept = std::fs::read_dir(&cache).unwrap().count();
        assert_eq!(kept, 2, "one file per proxy, not per password tried");
        let mode = std::fs::metadata(&cache).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "other users cannot list the file names");
        std::fs::remove_dir_all(cache).unwrap();
    }

    #[test]
    fn a_country_becomes_its_usual_browser_locale() {
        for (country, locale) in [
            ("DE", "de-DE"),
            ("BR", "pt-BR"),
            ("US", "en-US"),
            ("NG", "en-NG"),
        ] {
            assert_eq!(super::locale(country), locale);
        }
    }
}
