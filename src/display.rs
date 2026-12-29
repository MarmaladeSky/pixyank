// SPDX-License-Identifier: GPL-3.0-or-later

//! Data exchanged with the desktop. All positions are in screenshot pixels.
use crate::{
    wait::{Ready, Wait},
    windows::Windows,
};
use image::RgbaImage;
use std::error::Error;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub(crate) type Point = (f64, f64);

pub(crate) struct Capture<D> {
    pub(crate) image: RgbaImage,
    pub(crate) windows: Windows,
    pub(crate) overlay: D,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Input {
    Motion,
    Primary { down: bool, point: Option<Point> },
    OtherButtonReleased,
    Tab { shift: bool },
    Enter,
    CtrlC,
    Escape,
    Close,
}

pub(crate) struct Update {
    pub(crate) input: Vec<Input>,
    pub(crate) pointer: Option<Point>,
    pub(crate) scale: f32,
    pub(crate) resized: bool,
    pub(crate) configured: bool,
}

pub(crate) trait Overlay {
    fn events(&mut self) -> Result<Update>;
    fn present(&mut self, frame: RgbaImage) -> Result<()>;
    fn wait(&mut self, wait: Wait<'_>) -> Result<Ready>;
}
