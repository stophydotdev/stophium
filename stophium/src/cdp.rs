//! DevTools: one socket to the browser, and the frames, elements, scripts and input reached
//! through it.

pub(crate) mod element;
pub(crate) mod eval;
pub(crate) mod frame;
pub(crate) mod input;
pub(crate) mod reference;
mod socket;
pub(crate) mod target;

pub(crate) use socket::{
    Answered, Call, Connection, Event, Inline, Outbox, World, field, text, unknown,
};
