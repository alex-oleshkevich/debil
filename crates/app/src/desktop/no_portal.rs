//! Only Linux needs to be asked for mouse and keyboard this way.

use anyhow::Result;
use std::convert::Infallible;
use std::path::Path;

pub struct Portal {
    pub is_over: bool,
    never: Infallible,
}

pub fn is_needed() -> bool {
    false
}

pub fn symbol(_: char) -> u32 {
    0
}

impl Portal {
    pub fn connect(_: &Path) -> Result<Self> {
        anyhow::bail!("There is no portal here.")
    }
    pub fn location(&self) -> Option<(i32, i32)> {
        match self.never {}
    }
    pub fn spot(&self, _: (i32, i32), _: usize, _: usize, _: (f64, f64)) -> Result<(i32, i32)> {
        match self.never {}
    }
    pub fn go(&mut self, _: i32, _: i32) -> Result<()> {
        match self.never {}
    }
    pub fn button(&mut self, _: i32, _: bool) -> Result<()> {
        match self.never {}
    }
    pub fn scroll(&mut self, _: i32) -> Result<()> {
        match self.never {}
    }
    pub fn key(&mut self, _: u32, _: bool) -> Result<()> {
        match self.never {}
    }
    pub fn text(&mut self, _: &str) -> Result<()> {
        match self.never {}
    }
}
