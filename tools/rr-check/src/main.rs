// SPDX-License-Identifier: MIT
//! `rr-check`: every ray reconstruction this card has, through the Runtime's own interface, held
//! against a clean picture. It writes `report.txt` and pictures into a folder to send back.
#![cfg(windows)]
mod gpu;
mod lanes;
mod picture;
mod scene;

use gpu::{Gpu, Result};
use std::path::PathBuf;

const HELP: &str = "rr-check [--render 960x544] [--nvidia DIR] [--fidelityfx DIR] [--xess DIR]
         [--out DIR] [--only TEXT] [--bright 1] [--layer] [--validate] [--streamline] [--warp] [--quick]

Renders a small room at the render size, reconstructs it at twice that, and compares with a clean
picture. DIR default to nvidia, fidelityfx and xess beside this program.
  --only TEXT  only the runs whose name contains TEXT
  --bright X   all light of the room times X; errors are taken back at 1
  --layer      with Direct3D's debug layer, whose errors are reported
  --validate   AMD's library checks every call and says what it does not like
  --streamline DLSS through Streamline, in place of NGX alone
  --warp       on Windows' software adapter: what a card without the feature gets
  --quick      fewer samples for the clean picture and no pictures";

pub struct Options {
    pub render: [u32; 2],
    pub nvidia: PathBuf,
    pub fidelityfx: PathBuf,
    pub xess: PathBuf,
    pub out: PathBuf,
    pub only: String,
    pub bright: f32,
    pub layer: bool,
    pub validate: bool,
    pub streamline: bool,
    pub warp: bool,
    pub quick: bool,
}

fn options() -> Result<Options> {
    let here = std::env::current_exe()?;
    let here = here.parent().ok_or("no folder")?;
    let mut options = Options {
        render: [960, 544],
        nvidia: here.join("nvidia"),
        fidelityfx: here.join("fidelityfx"),
        xess: here.join("xess"),
        out: here.join("rr-check-result"),
        only: String::new(),
        bright: 1.0,
        layer: false,
        validate: false,
        streamline: false,
        warp: false,
        quick: false,
    };
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "--render" => {
                let text = value()?;
                let (width, height) = text.split_once('x').ok_or("--render WIDTHxHEIGHT")?;
                options.render = [width.parse()?, height.parse()?];
            }
            "--nvidia" => options.nvidia = value()?.into(),
            "--fidelityfx" => options.fidelityfx = value()?.into(),
            "--xess" => options.xess = value()?.into(),
            "--out" => options.out = value()?.into(),
            "--only" => options.only = value()?,
            "--bright" => options.bright = value()?.parse()?,
            "--layer" => options.layer = true,
            "--validate" => options.validate = true,
            "--streamline" => options.streamline = true,
            "--warp" => options.warp = true,
            "--quick" => options.quick = true,
            _ => {
                println!("{HELP}");
                std::process::exit(2);
            }
        }
    }
    for folder in [
        &mut options.nvidia,
        &mut options.fidelityfx,
        &mut options.xess,
    ] {
        *folder = std::path::absolute(&*folder)?;
    }
    Ok(options)
}

fn run() -> Result<bool> {
    let options = options()?;
    std::fs::create_dir_all(&options.out)?;
    let gpu = Gpu::open(options.warp, options.layer)?;
    lanes::all(gpu, options)
}

fn main() {
    match run() {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            eprintln!("rr-check: {error}");
            std::process::exit(1);
        }
    }
}
