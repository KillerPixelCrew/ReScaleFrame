// SPDX-License-Identifier: MIT
//! Compares the SR backends of the Runtime on made scenes whose true picture is known. README.md
//! says how to run it and what the numbers are.
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod measure;
#[cfg(windows)]
mod methods;
#[cfg(windows)]
mod png;
#[cfg(windows)]
mod scene;

#[cfg(all(windows, test))]
mod checks;
#[cfg(all(windows, test))]
mod vulkan;

#[cfg(windows)]
fn half(bits: u16) -> f32 {
    let (sign, exponent, fraction) = (bits >> 15, bits >> 10 & 31, f32::from(bits & 1023));
    let size = match exponent {
        0 => fraction * 2f32.powi(-24),
        31 if fraction != 0.0 => f32::NAN,
        31 => f32::INFINITY,
        _ => (1.0 + fraction / 1024.0) * 2f32.powi(i32::from(exponent) - 15),
    };
    if sign == 1 { -size } else { size }
}

#[cfg(windows)]
mod run {
    use crate::gpu::{Gpu, Result, Texture};
    use crate::measure::{KINDS, Measured, Meter};
    use crate::methods::{Folders, Frame, Method, Rsf, Shape, Staa, Taa, VERBOSE};
    use crate::scene::{ALL, EVENT, Inputs, Scenario, Scene};
    use crate::{half, png};
    use rsf_game_sys::sampling::{halton_f32, vendor_sampling};
    use rsf_orchestrator::sys::*;
    use std::ffi::CString;
    use std::path::PathBuf;
    use windows::Win32::Graphics::Dxgi::Common::*;

    pub struct Options {
        output: [u32; 2],
        scales: Vec<f32>,
        scenes: Vec<Scenario>,
        methods: Vec<String>,
        folders: Folders,
        samples: u32,
        frames: Option<(u32, u32)>,
        pictures: Option<PathBuf>,
        crop: [u32; 4],
        kinds: bool,
        csv: Option<PathBuf>,
        debug: bool,
    }

    const HELP: &str = "rsf-upscaling-bench [--output WxH] [--scales 1,1.5,2,3] [--scenes a,b] \
[--methods taa,stuaa,fsr3,fsr4,xess,dlss] [--fsr DIR] [--xess DIR] [--dlss DIR] [--samples N] \
[--frames WARM,MEASURED] [--pictures DIR] [--crop X,Y,W,H] [--kinds] [--csv FILE] [--debug] \
[--verbose]\nA stuaa method takes options: stuaa:frames=12:wide:debug";

    fn numbers<T: std::str::FromStr>(text: &str) -> Result<Vec<T>> {
        text.split([',', 'x'])
            .map(|part| part.parse().map_err(|_| format!("not a number: {part}")))
            .collect()
    }

    fn folder(path: &str) -> Result<CString> {
        let full = std::path::absolute(path).map_err(|e| e.to_string())?;
        CString::new(full.to_string_lossy().into_owned()).map_err(|e| e.to_string())
    }

    pub fn options() -> Result<Options> {
        let mut made = Options {
            output: [2560, 1440],
            scales: vec![1.0, 1.5, 2.0, 3.0],
            scenes: ALL.to_vec(),
            methods: ["taa", "stuaa", "fsr3", "fsr4", "xess", "dlss"]
                .map(String::from)
                .to_vec(),
            folders: Folders::default(),
            samples: 64,
            frames: None,
            pictures: None,
            crop: [0; 4],
            kinds: false,
            csv: None,
            debug: false,
        };
        let mut arguments = std::env::args().skip(1);
        while let Some(name) = arguments.next() {
            match name.as_str() {
                "--kinds" => made.kinds = true,
                "--debug" => made.debug = true,
                "--verbose" => VERBOSE.store(true, std::sync::atomic::Ordering::Relaxed),
                "--help" => return Err(HELP.into()),
                _ => {
                    let value = arguments
                        .next()
                        .ok_or_else(|| format!("{name} needs a value\n{HELP}"))?;
                    let four = || -> Result<[u32; 4]> {
                        numbers(&value)?
                            .try_into()
                            .map_err(|_| "four numbers".to_owned())
                    };
                    let two = || -> Result<[u32; 2]> {
                        numbers(&value)?
                            .try_into()
                            .map_err(|_| "two numbers".to_owned())
                    };
                    match name.as_str() {
                        "--output" => made.output = two()?,
                        "--scales" => made.scales = numbers(&value)?,
                        "--samples" => made.samples = numbers(&value)?[0],
                        "--frames" => made.frames = Some(two()?.into()),
                        "--crop" => made.crop = four()?,
                        "--pictures" => made.pictures = Some(value.into()),
                        "--csv" => made.csv = Some(value.into()),
                        "--fsr" => made.folders.fsr = folder(&value)?,
                        "--xess" => made.folders.xess = folder(&value)?,
                        "--dlss" => made.folders.dlss = folder(&value)?,
                        "--methods" => made.methods = value.split(',').map(String::from).collect(),
                        "--scenes" => {
                            made.scenes = value
                                .split(',')
                                .map(|part| {
                                    ALL.into_iter()
                                        .find(|scene| scene.name() == part)
                                        .ok_or_else(|| format!("no scene {part}"))
                                })
                                .collect::<Result<_>>()?
                        }
                        _ => return Err(format!("unknown: {name}\n{HELP}")),
                    }
                }
            }
        }
        Ok(made)
    }

    struct Entry {
        name: String,
        method: Box<dyn Method>,
        output: Texture,
        meter: Meter,
        phases: u32,
        lod_bias: f32,
        memory: u64,
        times: Vec<f64>,
        measured: Vec<Measured>,
        failed: Option<String>,
    }

    fn stuaa_options(words: &str) -> Result<rsf_stuaa_options> {
        let mut options = rsf_stuaa_options {
            struct_size: size_of::<rsf_stuaa_options>() as u32,
            abi_version: RSF_STUAA_ABI_VERSION,
            ..Default::default()
        };
        for word in words.split(':').skip(1) {
            match word.split_once('=') {
                Some(("frames", value)) => options.frames = numbers(value)?[0],
                None if word == "wide" => options.wide_color = 1,
                None if word == "debug" => options.debug = 1,
                _ => return Err(format!("unknown STUAA option {word}")),
            }
        }
        Ok(options)
    }

    fn entry(gpu: &mut Gpu, name: &str, shape: &Shape, folders: &Folders) -> Result<Entry> {
        let output = gpu.texture(shape.output, DXGI_FORMAT_R16G16B16A16_FLOAT, 1)?;
        let meter = Meter::new(gpu, shape.output)?;
        let before = gpu.memory();
        let kind = name.split(':').next().unwrap_or_default();
        let backend = match kind {
            "taa" | "staa" => RSF_SR_FSR3, // for its jitter and texture bias
            "stuaa" => RSF_SR_STUAA,
            "fsr2" => RSF_SR_FSR2,
            "fsr3" => RSF_SR_FSR3,
            "fsr4" => RSF_SR_FSR4,
            "xess" => RSF_SR_XESS,
            "dlss" => RSF_SR_DLSS,
            _ => return Err(format!("no method {name}")),
        };
        let method: Box<dyn Method> = if kind == "taa" {
            Box::new(Taa::new(gpu, shape)?)
        } else if kind == "staa" {
            let reads = name.split_once(':').map_or("16", |(_, reads)| reads);
            Box::new(Staa::new(gpu, shape, reads)?)
        } else {
            let mut rsf = Rsf::new(gpu, backend, shape, folders)?;
            if backend == RSF_SR_STUAA {
                rsf.stuaa = Some(stuaa_options(name)?);
            }
            Box::new(rsf)
        };
        let made = gpu.memory().saturating_sub(before);
        let sampling = vendor_sampling(backend, shape.render[0], shape.output[0]);
        Ok(Entry {
            name: name.into(),
            method,
            output,
            meter,
            phases: sampling.phases,
            lod_bias: sampling.lod_bias,
            memory: made,
            times: Vec::new(),
            measured: Vec::new(),
            failed: None,
        })
    }

    fn jitter(frame: u32, phases: u32) -> [f32; 2] {
        [2, 3].map(|base| halton_f32(frame % phases + 1, base) - 0.5)
    }

    fn median(times: &[f64]) -> f64 {
        let mut sorted = times.to_vec();
        sorted.sort_by(f64::total_cmp);
        sorted.get(sorted.len() / 2).copied().unwrap_or(f64::NAN)
    }

    /// The picture as the measure sees it, cut to the crop.
    fn save(gpu: &mut Gpu, texture: &Texture, crop: [u32; 4], path: PathBuf) -> Result<()> {
        let bytes = gpu.download(texture, 8)?;
        let [x, y, w, h] = if crop[2] == 0 {
            [0, 0, texture.size[0], texture.size[1]]
        } else {
            crop
        };
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for row in y..y + h {
            for column in x..x + w {
                let at = ((row * texture.size[0] + column) * 8) as usize;
                for channel in 0..3 {
                    let at = at + channel * 2;
                    let c = half(u16::from_le_bytes([bytes[at], bytes[at + 1]])).max(0.0);
                    rgb.push(((c / (1.0 + c)).powf(1.0 / 2.2) * 255.0 + 0.5) as u8);
                }
            }
        }
        png::write(&path, [w, h], &rgb).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn main(options: Options) -> Result<()> {
        let mut gpu = Gpu::new(options.debug, false)?;
        println!(
            "{}, driver {}, output {}x{}, {} samples a pixel in the true picture",
            gpu.name, gpu.driver, options.output[0], options.output[1], options.samples
        );
        let scene = Scene::new(&mut gpu)?;
        let truth = gpu.texture(options.output, DXGI_FORMAT_R16G16B16A16_FLOAT, 1)?;
        let kinds = gpu.texture(options.output, DXGI_FORMAT_R32_UINT, 1)?;
        let moved = gpu.texture(options.output, DXGI_FORMAT_R16G16_FLOAT, 1)?;
        let exposure = gpu.texture([1, 1], DXGI_FORMAT_R32_FLOAT, 1)?;
        gpu.fill(&exposure, 0, &1f32.to_le_bytes())?;
        let mut csv = String::from("scale,scene,method,frame,kind,error,flicker,sharpness,count\n");
        if let Some(pictures) = &options.pictures {
            std::fs::create_dir_all(pictures).map_err(|e| e.to_string())?;
        }
        for &scale in &options.scales {
            let render = options.output.map(|v| (v as f32 / scale).round() as u32);
            let shape = Shape {
                render,
                output: options.output,
            };
            println!("\n== scale {scale}: {}x{}", render[0], render[1]);
            let inputs = Inputs::new(&gpu, render)?;
            for &scenario in &options.scenes {
                let mut entries = Vec::new();
                for name in &options.methods {
                    match entry(&mut gpu, name, &shape, &options.folders) {
                        Ok(entry) => entries.push(entry),
                        Err(error) => println!("  {name} left out: {error}"),
                    }
                }
                let (warm, measured) = match options.frames {
                    Some(frames) if !scenario.has_event() => frames,
                    _ => scenario.frames(),
                };
                for number in 0..warm + measured {
                    scene.truth(
                        &mut gpu,
                        (scenario, number),
                        options.samples,
                        &truth,
                        [&kinds, &moved],
                    );
                    gpu.submit()?;
                    for entry in entries.iter_mut().filter(|entry| entry.failed.is_none()) {
                        let now = jitter(number, entry.phases);
                        let at = (scenario, number);
                        scene.draw(&mut gpu, at, now, entry.lod_bias, &inputs);
                        gpu.submit()?;
                        let frame = Frame {
                            scenario,
                            number,
                            jitter: now,
                            previous_jitter: jitter(number.saturating_sub(1), entry.phases),
                            inputs: &inputs,
                            exposure: &exposure,
                            output: &entry.output,
                            pre_exposure: 1.0,
                        };
                        let held = gpu.memory();
                        let from = gpu.stamp();
                        let recorded = entry.method.record(&mut gpu, &shape, &frame);
                        let to = gpu.stamp();
                        if number + 1 >= warm {
                            entry
                                .meter
                                .record(&mut gpu, &entry.output, &truth, [&kinds, &moved]);
                        }
                        let stamps = gpu.submit()?;
                        if number == 0 {
                            // What a method makes only when it sees the first frame.
                            entry.memory += gpu.memory().saturating_sub(held);
                        }
                        if let Err(error) = recorded {
                            println!("  {} failed: {error}", entry.name);
                            entry.failed = Some(error);
                            continue;
                        }
                        entry.times.push(stamps[to] - stamps[from]);
                        // The frame before the first measured one only gives its error.
                        if number + 1 == warm {
                            entry.meter.read()?;
                        } else if number >= warm {
                            let sums = entry.meter.read()?;
                            for (kind, sums) in KINDS.iter().zip(&sums.0) {
                                if sums.count > 0.0 {
                                    csv.push_str(&format!(
                                        "{scale},{},{},{number},{kind},{:.4},{:.4},{:.4},{}\n",
                                        scenario.name(),
                                        entry.name,
                                        sums.error(),
                                        sums.flicker(),
                                        sums.sharpness(),
                                        sums.count
                                    ));
                                }
                            }
                            entry.measured.push(sums);
                        }
                    }
                }
                report(scenario, &entries, options.kinds);
                if let Some(pictures) = &options.pictures {
                    let start = format!("{}-{scale}", scenario.name());
                    let path = |name: &str| pictures.join(format!("{start}-{name}.png"));
                    save(&mut gpu, &truth, options.crop, path("truth"))?;
                    for entry in &entries {
                        let name = entry.name.replace([':', '='], "_");
                        save(&mut gpu, &entry.output, options.crop, path(&name))?;
                    }
                }
                gpu.submit()?;
                for message in gpu.messages() {
                    println!("  D3D12: {message}");
                }
            }
        }
        if let Some(path) = &options.csv {
            std::fs::write(path, csv).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn report(scenario: Scenario, entries: &[Entry], kinds: bool) {
        println!("-- {}", scenario.name());
        for entry in entries.iter().filter(|entry| entry.failed.is_none()) {
            let mut whole = Measured::default();
            for measured in &entry.measured {
                whole.add(measured);
            }
            let all = whole.all();
            print!(
                "{:<26} error {:6.2}  flicker {:6.2}  sharp {:4.2}  {:6.3} ms  {:4} MiB",
                entry.name,
                all.error(),
                all.flicker(),
                all.sharpness(),
                median(&entry.times[entry.times.len() / 2..]),
                entry.memory >> 20
            );
            if all.broken > 0.0 {
                print!("  NOT NUMBERS: {}", all.broken);
            }
            println!();
            if scenario.has_event() {
                let curve: Vec<String> = [0, 1, 2, 4, 7, 11, 15, 23, 31]
                    .iter()
                    .filter_map(|&at| entry.measured.get(at))
                    .map(|m| format!("{:.1}", m.all().error()))
                    .collect();
                println!("    error after {EVENT}: {}", curve.join(" "));
            }
            if kinds {
                let line: Vec<String> = KINDS
                    .iter()
                    .zip(&whole.0)
                    .filter(|(_, sums)| sums.count > 0.0)
                    .map(|(kind, sums)| format!("{kind} {:.1}/{:.1}", sums.error(), sums.flicker()))
                    .collect();
                println!("    {}", line.join("  "));
            }
        }
    }
}

#[cfg(windows)]
fn main() {
    if let Err(error) = run::options().and_then(run::main) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("the bench needs Direct3D 12");
    std::process::exit(1);
}
