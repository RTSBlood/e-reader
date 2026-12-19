//! Pure logic of the reader: layout, tiles, anchors, scrolling, zoom and
//! page turning, testable without a window.

pub mod anchor;
pub mod control;
pub mod display;
pub mod input;
pub mod layout;
pub mod motion;
pub mod reader;
pub mod tiles;
pub mod turn;

pub use anchor::{Anchor, ReflowMap};
pub use control::NavKey;
pub use display::{Display, PageDisplay, TurnDisplay};
pub use reader::{Placed, ReaderView, Signal, ViewConfig};
