//! The tab and frame a page command works in, from the session's record.

use crate::browser::tab::{self, Tab};
use crate::cdp::frame::Frame;
use crate::cli::commands::{Context, current_attached};
use crate::cli::session::Record;
use crate::failure::Result;

/// What a page command works on: the session's record, its tab and the frame in that tab.
pub(crate) struct Scope {
    pub(crate) record: Record,
    pub(crate) tab: Tab,
    pub(crate) frame: Frame,
}

impl Scope {
    /// The session's current tab, and the frame chosen in it or else its main frame.
    pub(crate) fn open(context: &Context) -> Result<Self> {
        let (record, mut connection, tab, attached) = current_attached(context)?;
        connection.know_worlds(&record.carried.worlds);
        tab::enable_sending(&mut connection, &attached)?;
        let mut frame = Frame::main(connection, attached);
        if let Some(chosen) = record.carried.frames.get(&tab.id) {
            frame.enter(chosen)?;
        }
        Ok(Self { record, tab, frame })
    }

    /// Saves this tab as the one later commands use, with the isolated worlds they can use again.
    pub(crate) fn save(&mut self, context: &Context) -> Result<()> {
        self.record.carried.worlds = self.frame.connection.worlds();
        context.keep(&mut self.record, &self.tab.id)
    }
}
