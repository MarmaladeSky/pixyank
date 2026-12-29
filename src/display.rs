// SPDX-License-Identifier: GPL-3.0-or-later

//! Data exchanged with the desktop. All positions are in screenshot pixels.
use crate::{
    wait::{Ready, Wait},
    windows::Windows,
};
use image::RgbaImage;
use std::error::Error;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub type Point = (f64, f64);

pub struct Capture<D> {
    pub image: RgbaImage,
    pub windows: Windows,
    pub overlay: D,
}

#[derive(Debug, PartialEq)]
pub enum Input {
    Motion,
    Primary { down: bool, point: Option<Point> },
    OtherButtonReleased,
    Tab { shift: bool },
    Enter,
    CtrlC,
    Escape,
    Close,
}

pub struct Update {
    pub input: Vec<Input>,
    pub pointer: Option<Point>,
    pub scale: f32,
    pub resized: bool,
    pub configured: bool,
}

pub trait Overlay {
    fn events(&mut self) -> Result<Update>;
    fn present(&mut self, frame: RgbaImage) -> Result<()>;
    fn wait(&mut self, wait: Wait<'_>) -> Result<Ready>;
}
