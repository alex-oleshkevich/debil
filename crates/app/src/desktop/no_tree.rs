//! What is in the windows of other programs is only read on Linux so far.

use anyhow::{Result, bail};
use std::convert::Infallible;
use std::sync::atomic::AtomicBool;

pub struct Tree(Infallible);

impl Tree {
    pub fn connect() -> Result<Self> {
        bail!("Programs can only be read on Linux so far. Use screenshot.")
    }
    pub fn names(&self) -> Result<Vec<String>> {
        match self.0 {}
    }
    pub fn read(&mut self, _: Option<&str>, _: bool, _: impl Fn(&str) -> bool) -> Result<String> {
        match self.0 {}
    }
    pub fn program_of(&self, _: u64) -> Option<&str> {
        match self.0 {}
    }
    pub fn press(&self, _: u64, _: &AtomicBool) -> Result<()> {
        match self.0 {}
    }
    pub fn write(&self, _: u64, _: &str, _: &AtomicBool) -> Result<bool> {
        match self.0 {}
    }
    pub fn reveal(&self, _: u64, _: &AtomicBool) -> Result<()> {
        match self.0 {}
    }
}

pub fn is_exactly(program: &str, wanted: &str) -> bool {
    program.trim().to_lowercase() == wanted.trim().to_lowercase()
}

pub fn is_called(program: &str, wanted: &str) -> bool {
    let (program, wanted) = (program.to_lowercase(), wanted.trim().to_lowercase());
    !wanted.is_empty() && program.contains(&wanted)
}
