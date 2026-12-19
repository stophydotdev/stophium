use crate::browser::tab::{self, Tab};
use crate::cdp::frame::Frame;
use crate::cli::commands::{Context, current_attached};
use crate::cli::session::Record;
use crate::failure::Result;

pub(crate) struct Scope {
    pub(crate) record: Record,
    pub(crate) tab: Tab,
    pub(crate) frame: Frame,
}

impl Scope {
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

    pub(crate) fn save(&mut self, context: &Context) -> Result<()> {
        self.record.carried.worlds = self.frame.connection.worlds();
        context.keep(&mut self.record, &self.tab.id)
    }
}
