//! `graineo-dev gpu-warm open|all|<name>`: opens the card only, or builds one or every GPU path of the app on this computer's card, one after another, with the time each
//! takes: which shaders the driver's compiler refuses, and which hold a first photo up. Fails when one was refused.

use anyhow::{bail, Result};

pub fn run(which: &str) -> Result<()> {
    match pools::shared_gpu() {
        Ok(d) => println!("open: {} ({:?}, driver {} {})", d.info.name, d.info.backend, d.info.driver, d.info.driver_info),
        Err(e) => bail!("the card does not open: {e:?}"),
    }
    if which == "open" {
        return leave();
    }
    develop::register_gpu_warm_up();
    rawdev::register_gpu_warm_up();
    masks::register_gpu_warm_up();
    pools::gpu_warm::register(&develop::film::WARM);
    let before = pools::gpu_errors();
    for w in pools::gpu_warm::order(None).into_iter().filter(|w| which == "all" || w.label == which) {
        eprintln!("{} ...", w.label);
        let started = std::time::Instant::now();
        let errors = pools::gpu_errors();
        (w.run)();
        let took = started.elapsed().as_secs_f64();
        println!("{:<28} {took:>7.2} s{}", w.label, if pools::gpu_errors() > errors { "  ERRORS" } else { "" });
    }
    if pools::gpu_errors() > before {
        bail!("{} GPU errors", pools::gpu_errors() - before);
    }
    leave()
}

/// Ends like the app: nothing of this program is left in the driver.
fn leave() -> Result<()> {
    if !pools::ending::finish(pools::ending::PATIENCE) {
        bail!("the driver did not come back");
    }
    Ok(())
}
