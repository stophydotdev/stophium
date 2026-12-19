//! What a pool's browsers block: images, fonts and media when the browser can, which only
//! stophium's Chromium can, and what the caller asked for, which then must be possible.

use crate::browser::Launch;
use crate::browser::launch::can_block;
use crate::failure::{Code, Failure, Result};
use crate::net::block::Blocked;

/// What a read rarely needs and a page spends most of its bytes on.
const HEAVY: [Blocked; 3] = [Blocked::Images, Blocked::Fonts, Blocked::Media];

/// `launch` with the heavy resources blocked when `heavy` and the browser can block. A
/// `launch.block` the browser cannot carry out fails now, as a `usage` failure, rather than
/// when the first read starts it.
pub(crate) fn with_blocking(mut launch: Launch, heavy: bool) -> Result<Launch> {
    let chrome = launch.options()?.identity.chrome();
    let able = chrome.as_deref().map(can_block);
    match able {
        Ok(Err(why)) if !launch.block.is_empty() => Err(Failure::new(Code::Usage, why)),
        Ok(Ok(())) if heavy => {
            let missing: Vec<Blocked> = HEAVY
                .into_iter()
                .filter(|kind| !launch.block.contains(kind))
                .collect();
            launch.block.extend(missing);
            Ok(launch)
        }
        _ => Ok(launch),
    }
}

#[cfg(test)]
mod tests {
    use super::{HEAVY, with_blocking};
    use crate::browser::Launch;
    use crate::failure::Code;
    use crate::net::block::Blocked;

    #[test]
    fn a_browser_that_cannot_block_blocks_nothing_unless_asked_and_then_says_why() {
        let stock = Launch {
            chrome: Some("/bin/false".into()),
            ..Launch::default()
        };
        assert_eq!(with_blocking(stock.clone(), true).unwrap().block, []);
        let asked = Launch {
            block: vec![Blocked::Images],
            ..stock
        };
        let refused = with_blocking(asked, true).unwrap_err();
        assert_eq!(refused.code, Code::Usage);
        assert!(
            refused.to_string().contains("libstophium_block"),
            "{refused}"
        );
    }

    #[test]
    fn a_browser_that_can_block_blocks_the_heavy_resources_once() {
        let dir = std::env::temp_dir().join(format!("stophium-blocking-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("chrome"), "").unwrap();
        std::fs::write(dir.join("libstophium_block.so"), "").unwrap();
        let able = Launch {
            chrome: Some(dir.join("chrome")),
            block: vec![Blocked::Fonts],
            ..Launch::default()
        };
        let block = with_blocking(able.clone(), true).unwrap().block;
        assert_eq!(block.len(), 3);
        assert!(HEAVY.iter().all(|kind| block.contains(kind)));
        assert_eq!(with_blocking(able, false).unwrap().block, [Blocked::Fonts]);
        std::fs::remove_dir_all(dir).ok();
    }
}
