//! `graineo-dev gpu-memory-test`: the card's budget, its losses and how graineo comes back from them
//! (`pools::gpu_ledger`, `pools::gpu_health`, 1.9.1) on the real device, without a window – for the Windows test
//! package (scripts/wintest) and on the Mac (Metal).
//!
//! `gpu-memory-test <output folder> [--timeout <s>] [--checks a,b,…] [photos…]` runs every check in its own process
//! (`--check <name>`, so a crash or a hang of one check does not stop the others) with a time limit, writes
//! `<label>-<check>.txt` per check and `<label>-summary.txt`; the label is the backend asked for in `WGPU_BACKEND`
//! (`default` without it). Every check ends with one line `RESULT <check> PASS|FAIL|SKIP <reason>`.
//!
//! Checks:
//! - `adapter`: adapters, the one taken and why, the card's memory as the native API reports it, budget and limits;
//! - `recover`: the device is lost (destroyed as a driver reset leaves it) – the next job opens a new one and computes
//!   the same pixels on the card;
//! - `timeout`: a wait that ran out is not a loss (the device stays, the budget is lowered);
//! - `look-50mp`: clarity of the look stage on a synthetic 50-MP image (8192 × 6144): on the card when it fits the
//!   budget, else on the processor – in no case a lost device;
//! - `oom-real`: card buffers up to 1.25 × the card's memory (at most 8 GB), all touched in one submission (what pages
//!   or overflows a small card): afterwards a job must compute on the card again (no loss, or a loss that was
//!   recovered). Only on a discrete card outside macOS: integrated graphics share the machine's memory, filling it
//!   starves the whole system (SKIP there);
//! - `card-vs-cpu`: the look stage on the card against the processor (4 MP);
//! - `photos`: each photo given developed at full resolution with clarity (the app's export path): time, where it
//!   computed, losses.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

const CHECKS: [&str; 7] = ["adapter", "recover", "timeout", "look-50mp", "oom-real", "card-vs-cpu", "photos"];
const MB: u64 = 1 << 20;
/// Resident memory a check may reach before it is ended (see [`resident_bytes`]).
const RSS_LIMIT: u64 = 6 << 30;

/// Resident memory of process `pid` (macOS, Linux: `ps`; elsewhere unknown).
fn resident_bytes(pid: u32) -> Option<u64> {
    if cfg!(windows) {
        return None;
    }
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().ok().map(|kb| kb * 1024)
}

enum Outcome {
    Pass(String),
    Fail(String),
    Skip(String),
}

pub fn run(args: &[String]) -> Result<()> {
    if args.first().map(String::as_str) == Some("--check") {
        let name = args.get(1).context("check name missing")?;
        return check(name, &args[2..]);
    }
    let out = std::path::PathBuf::from(args.first().context("usage: gpu-memory-test <output folder> [--timeout <s>] [--checks a,b] [photos…]")?);
    let mut timeout = Duration::from_secs(300);
    let mut checks: Vec<String> = CHECKS.iter().map(|s| s.to_string()).collect();
    let mut photos = Vec::new();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--timeout" => {
                timeout = Duration::from_secs(args.get(i + 1).context("--timeout <s>")?.parse()?);
                i += 1;
            }
            "--checks" => {
                checks = args.get(i + 1).context("--checks a,b")?.split(',').map(str::to_string).collect();
                i += 1;
            }
            p => photos.push(p.to_string()),
        }
        i += 1;
    }
    std::fs::create_dir_all(&out)?;
    let label = std::env::var("WGPU_BACKEND").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "default".into());
    let exe = std::env::current_exe()?;
    let mut summary = Vec::new();
    for name in &checks {
        if !CHECKS.contains(&name.as_str()) {
            bail!("unknown check {name}; known: {}", CHECKS.join(", "));
        }
        let file = out.join(format!("{label}-{name}.txt"));
        let log = std::fs::File::create(&file)?;
        let t = Instant::now();
        let mut child = std::process::Command::new(&exe).arg("gpu-memory-test").arg("--check").arg(name).args(&photos).stdout(log.try_clone()?).stderr(log).spawn()?;
        let mut over = None;
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break Some(s);
            }
            // a hard memory limit per check: a check that grows past it is ended before the system starves
            let rss = resident_bytes(child.id());
            if t.elapsed() > timeout || rss.is_some_and(|r| r > RSS_LIMIT) {
                over = rss.filter(|r| *r > RSS_LIMIT);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let result = text.lines().rev().find_map(|l| l.strip_prefix(&format!("RESULT {name} "))).map(str::to_string);
        let line = match (status, result) {
            (_, Some(r)) => r,
            (None, None) if over.is_some() => format!("FAIL ended at {} MB resident (limit {} MB)", over.unwrap_or(0) / MB, RSS_LIMIT / MB),
            (None, None) => format!("FAIL hung, ended after {} s", timeout.as_secs()),
            (Some(s), None) => format!("FAIL ended without a result ({s})"),
        };
        let line = format!("{label:<8} {name:<12} {line}  ({:.1} s)", t.elapsed().as_secs_f64());
        println!("{line}");
        summary.push(line);
    }
    let count = |w: &str| summary.iter().filter(|l| l.split_whitespace().nth(2) == Some(w)).count();
    let total = format!("SUMMARY {label}: {} PASS, {} FAIL, {} SKIP", count("PASS"), count("FAIL"), summary.len() - count("PASS") - count("FAIL"));
    println!("{total}");
    let mut f = std::fs::File::create(out.join(format!("{label}-summary.txt")))?;
    writeln!(f, "{}\n{total}", summary.join("\n"))?;
    Ok(())
}

fn check(name: &str, photos: &[String]) -> Result<()> {
    develop::install_gpu_hooks();
    let t = Instant::now();
    let outcome = std::panic::catch_unwind(|| match name {
        "adapter" => adapter(),
        "recover" => with_card(recover),
        "timeout" => with_card(timeout),
        "look-50mp" => with_card(look_50mp),
        "oom-real" => with_card(oom_real),
        "card-vs-cpu" => with_card(card_vs_cpu),
        "photos" => with_card(|| photos_check(photos)),
        _ => Ok(Outcome::Fail(format!("unknown check {name}"))),
    });
    let outcome = match outcome {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => Outcome::Fail(format!("error: {e:#}")),
        Err(p) => Outcome::Fail(format!("panic: {}", p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default())),
    };
    println!("--- card state: {}", pools::gpu_health::summary().unwrap_or_else(|| "no device opened".into()));
    for e in pools::gpu_health::recent_events() {
        println!("    {e}");
    }
    println!("time {:.1} s, card given up {}, GPU errors {}", t.elapsed().as_secs_f64(), pools::gpu::lost(), pools::gpu_errors());
    let (word, why) = match outcome {
        Outcome::Pass(w) => ("PASS", w),
        Outcome::Fail(w) => ("FAIL", w),
        Outcome::Skip(w) => ("SKIP", w),
    };
    println!("RESULT {name} {word} {why}");
    std::io::stdout().flush()?;
    Ok(())
}

/// Runs `f` only with a card; a card given up at the end fails every check (that is what 1.9.0 did after one loss).
fn with_card(f: impl FnOnce() -> Result<Outcome>) -> Result<Outcome> {
    if pools::shared_gpu().is_err() {
        return Ok(Outcome::Skip("no graphics card".into()));
    }
    let o = f()?;
    if pools::gpu::lost() {
        return Ok(Outcome::Fail("the card was given up for the session".into()));
    }
    Ok(o)
}

fn adapter() -> Result<Outcome> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
    let backends = desc.backends;
    let instance = wgpu::Instance::new(desc);
    for a in pollster::block_on(instance.enumerate_adapters(backends)) {
        let i = a.get_info();
        let l = a.limits();
        println!(
            "adapter: {} ({:?}, {:?}, vendor 0x{:04x}, device 0x{:04x}, driver {} {}); max buffer {} MB, max storage binding {} MB, max texture 2D {}",
            i.name, i.backend, i.device_type, i.vendor, i.device, i.driver, i.driver_info, l.max_buffer_size / MB, l.max_storage_buffer_binding_size as u64 / MB, l.max_texture_dimension_2d
        );
    }
    println!("physical memory: {} MB", pools::physical_memory().unwrap_or(0) / MB);
    let dev = match pools::shared_gpu() {
        Ok(d) => d,
        Err(e) => return Ok(Outcome::Skip(format!("no device: {e:?}"))),
    };
    let native = dev.card_memory();
    let book = pools::gpu_ledger::process_book();
    // a 50-MP image (8192 × 6144) as three f32 per pixel: one buffer of the look stage
    let big = 8192u64 * 6144 * 12;
    println!("device: {} ({:?}); card memory {}; budget {} MB; largest buffer {} MB; a 50-MP f32 buffer ({} MB) {}", dev.info.name, dev.info.backend, native.map_or("unknown".into(), |(b, u)| format!("{} MB, in use {} MB", b / MB, u.map_or(0, |u| u / MB))), book.budget() / MB, dev.max_buffer / MB, big / MB, if big <= dev.max_buffer { "fits a binding" } else { "does NOT fit a binding" });
    Ok(Outcome::Pass(format!("{} ({:?}), budget {} MB, card memory {} MB", dev.info.name, dev.info.backend, book.budget() / MB, native.map_or(0, |n| n.0 / MB))))
}

/// A small job on the shared device (clarity of the look stage, 1 MP): the pixels, and whether the card computed them.
fn small_job() -> (Vec<f32>, bool) {
    let (w, h) = (1024usize, 1024usize);
    let mut px = synthetic(w, h);
    let card = develop::look_gpu::local_contrast(develop::look_gpu::Pixels::F32(&mut px), w, h, 0.5, 0.3, w as f32, 1.0, true, [0, 0]);
    (px, card)
}

fn synthetic(w: usize, h: usize) -> Vec<f32> {
    (0..w * h * 3).map(|i| {
        let p = i / 3;
        let (x, y) = ((p % w) as f32, (p / w) as f32);
        (0.5 + 0.4 * ((x * 0.013).sin() * (y * 0.021).cos()) + 0.05 * (((i * 2654435761) % 1000) as f32 / 1000.0)).clamp(0.0, 1.0)
    })
    .collect()
}

fn recover() -> Result<Outcome> {
    let g1 = pools::shared_gpu().map_err(|e| anyhow::anyhow!("{e:?}"))?.generation;
    let (before, card) = small_job();
    if !card {
        return Ok(Outcome::Skip("the look stage did not run on the card before the loss".into()));
    }
    pools::gpu_device::simulate_loss("Device is lost (graineo-dev gpu-memory-test)");
    let (after, card) = small_job();
    let g2 = pools::gpu_device::opened().map_or(0, |d| d.generation);
    println!("before: device #{g1}; after the loss: device #{g2}, on the card {card}");
    if !card || g2 != g1 + 1 {
        return Ok(Outcome::Fail(format!("not on a new device after the loss (device #{g2}, card {card})")));
    }
    if before != after {
        let d = before.iter().zip(&after).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        return Ok(Outcome::Fail(format!("different pixels on the new device (largest difference {d})")));
    }
    Ok(Outcome::Pass(format!("device #{g1} lost, #{g2} computed the same pixels")))
}

fn timeout() -> Result<Outcome> {
    let g = pools::shared_gpu().map_err(|e| anyhow::anyhow!("{e:?}"))?.generation;
    let budget = pools::gpu_ledger::process_book().budget();
    pools::gpu_health::note_timeout(g, "graineo-dev wait", Duration::from_secs(20));
    let alive = pools::gpu_health::alive(g);
    let (_, card) = small_job();
    let lowered = pools::gpu_ledger::process_book().budget();
    println!("after one timeout: device #{g} alive {alive}, job on the card {card}, budget {} → {} MB", budget / MB, lowered / MB);
    Ok(if alive && card { Outcome::Pass(format!("one timeout kept the device, budget {} → {} MB", budget / MB, lowered / MB)) } else { Outcome::Fail(format!("alive {alive}, card {card}")) })
}

fn look_50mp() -> Result<Outcome> {
    let (w, h) = (8192usize, 6144usize);
    let mut px = synthetic(w, h);
    let losses = pools::gpu_health::losses();
    let budget = pools::gpu_ledger::process_book().budget();
    let t = Instant::now();
    let card = develop::look_gpu::local_contrast(develop::look_gpu::Pixels::F32(&mut px), w, h, 0.5, 0.3, w as f32, 1.0, true, [0, 0]);
    let card_ms = t.elapsed().as_millis();
    let need = (w * h) as u64 * pools::GPU_BYTES_PER_PIXEL;
    println!("50 MP: on the card {card} in {card_ms} ms; need {} MB, budget {} MB; losses {}", need / MB, budget / MB, pools::gpu_health::losses() - losses);
    if pools::gpu_health::losses() > losses {
        let (_, again) = small_job();
        return Ok(if again { Outcome::Pass(format!("the card was lost and came back (card {card}, {card_ms} ms)")) } else { Outcome::Fail("the card was lost and did not come back".into()) });
    }
    let fits = need <= budget;
    Ok(match (fits, card) {
        (true, true) => Outcome::Pass(format!("on the card in {card_ms} ms")),
        (false, false) => Outcome::Pass(format!("above the budget ({} MB > {} MB): on the processor, the card stays", need / MB, budget / MB)),
        (true, false) => Outcome::Fail("fits the budget but did not run on the card".into()),
        (false, true) => Outcome::Fail("above the budget but ran on the card".into()),
    })
}

/// Largest total this check ever allocates, whatever the card reports (a discrete card of up to 6 GB is overfilled;
/// a larger one is not, and that is fine for a test of small cards).
const OOM_CAP: u64 = 8 << 30;

fn oom_real() -> Result<Outcome> {
    let dev = pools::shared_gpu().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    // Only on a discrete card with memory of its own. On integrated graphics (Apple Silicon, Intel UHD) the card's
    // memory is the machine's: overfilling it starves the whole system (10.12.2026 a Mac with 16 GB hung in the
    // kernel watchdog and restarted while this check held 12 GB). There the real limit is tested only on the target
    // computer's discrete card; simulated errors cover the rest (`recover`, `timeout`, GRAINEO_GPU_FAIL).
    if dev.info.device_type != wgpu::DeviceType::DiscreteGpu || cfg!(target_os = "macos") {
        return Ok(Outcome::Skip(format!("{:?} shares the machine's memory: never filled to its limit", dev.info.device_type)));
    }
    let Some((card_memory, _)) = dev.card_memory() else {
        return Ok(Outcome::Skip("the card reports no memory size".into()));
    };
    let target = (card_memory / 4 * 5).min(OOM_CAP);
    let chunk = (256 * MB).min(dev.max_buffer);
    let losses = pools::gpu_health::losses();
    let scope = dev.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let mut buffers = Vec::new();
    let mut total = 0u64;
    while total < target {
        buffers.push(dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("oom test"), size: chunk, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }));
        total += chunk;
    }
    let oom = pollster::block_on(scope.pop());
    // touch every buffer in one submission: the card must hold all of them at once
    let mut enc = dev.device.create_command_encoder(&Default::default());
    for b in &buffers {
        enc.clear_buffer(b, 0, None);
    }
    // `None`: the submission did not reach the card (wgpu 31)
    let waited = dev.queue.submit([enc.finish()]).map(|index| pools::gpu_queue::poll_until(&dev.device, &index, Duration::from_secs(60), "oom test"));
    drop(buffers);
    println!("allocated {} MB of {} MB card memory: out-of-memory error {:?}; submission {:?}", total / MB, card_memory / MB, oom.map(|e| e.to_string()), waited);
    let (_, card) = small_job();
    let lost = pools::gpu_health::losses() - losses;
    println!("afterwards: losses {lost}, a small job on the card {card}");
    Ok(if card { Outcome::Pass(format!("{} MB asked, {lost} loss(es), the card computes again", total / MB)) } else { Outcome::Fail(format!("after {} MB the card does not compute any more ({lost} losses)", total / MB)) })
}

fn card_vs_cpu() -> Result<Outcome> {
    let (w, h) = (2304usize, 1728usize);
    let src = synthetic(w, h);
    let mut card = src.clone();
    let on_card = develop::look_gpu::local_contrast(develop::look_gpu::Pixels::F32(&mut card), w, h, 0.5, 0.3, w as f32, 1.0, true, [0, 0]);
    if !on_card {
        return Ok(Outcome::Skip("the look stage did not run on the card".into()));
    }
    let mut cpu = src;
    develop::look_gpu::cpu_only(|| develop::local_contrast::apply(&mut cpu, w, h, 0.5, 0.3, w as f32, 1.0, true, [0, 0]));
    let d = card.iter().zip(&cpu).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
    println!("clarity/texture 4 MP: largest difference card – processor {d:.6}");
    Ok(if d < 2e-3 { Outcome::Pass(format!("largest difference {d:.6}")) } else { Outcome::Fail(format!("largest difference {d:.6}")) })
}

fn photos_check(photos: &[String]) -> Result<Outcome> {
    if photos.is_empty() {
        return Ok(Outcome::Skip("no photos given".into()));
    }
    let mut lines = Vec::new();
    for p in photos {
        let path = std::path::Path::new(p);
        let Some(doc) = rawdev::RawDoc::open(path, &|| true).map_err(anyhow::Error::msg)? else {
            println!("{p}: not opened");
            continue;
        };
        let mut s = develop::Settings::default();
        s.clarity = 0.3;
        let watch = pools::compute_path::Watch::start();
        let losses = pools::gpu_health::losses();
        let t = Instant::now();
        let img = pools::card::with_purpose(pools::card::Purpose::Export, || doc.render_full(&s)).map_err(anyhow::Error::msg)?;
        let o = watch.finish();
        let line = format!("{}: {}×{} ({:.1} MP) in {} ms, path {} ({}), losses {}", path.file_name().unwrap_or_default().to_string_lossy(), img.width, img.height, (img.width * img.height) as f64 / 1e6, t.elapsed().as_millis(), o.path(), o.reason_keys(), pools::gpu_health::losses() - losses);
        println!("{line}");
        lines.push(line);
    }
    let (_, card) = small_job();
    Ok(if card { Outcome::Pass(format!("{} photo(s), the card computes afterwards", lines.len())) } else { Outcome::Fail("the card does not compute after the photos".into()) })
}
