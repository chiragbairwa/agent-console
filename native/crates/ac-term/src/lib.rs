//! The terminal grid of Ayojak, on alacritty_terminal.

mod grid;

pub use grid::{
    Cell, DEFAULT_BG, DEFAULT_FG, Damage, MouseAction, MouseButton, MouseMods, Rgb, TermGrid,
};
