//! Sumiya's controls. Radii stay between 2 and 6 points, fills are flat, and only
//! surfaces that float over the page cast a shadow. Every text given to a control is
//! ready to be shown: translation happens where the control is used.
mod buttons;
pub mod chart;
mod inputs;
mod layout;

pub use buttons::*;
pub use inputs::*;
pub use layout::*;

pub(crate) use crate::{icons, theme::*};
pub use rune::{Align, Color, Cursor, Cx, El, Icon, Side, TextStyle, Tx, col, el, icon, row, text};
pub use std::borrow::Cow;
