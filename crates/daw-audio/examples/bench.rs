//! Offline render speed check: `cargo run --release -p daw-audio --example bench`.
//! Prints how many times faster than realtime the demo project renders, plus a rough
//! breakdown (all FX bypassed / each channel muted) to show where the DSP time goes.

use daw_audio::render_project_to_buffers;
use daw_core::Project;
use std::collections::HashMap;
use std::time::Instant;

fn measure(label: &str, project: &Project) -> f64 {
    let sr = 48_000;
    let samples = HashMap::new();
    let mut best = f64::MAX;
    let mut secs_audio = 0.0;
    for _ in 0..3 {
        let t = Instant::now();
        let frames = render_project_to_buffers(project, sr, &samples);
        let elapsed = t.elapsed().as_secs_f64();
        secs_audio = frames.len() as f64 / f64::from(sr);
        best = best.min(elapsed);
    }
    let load = best / secs_audio * 100.0;
    println!("{label:<34} {secs_audio:6.1}s audio in {best:6.3}s  -> {load:5.1}% of one core");
    load
}

fn main() {
    let base = Project::default();
    measure("demo project", &base);

    let mut no_fx = base.clone();
    for bus in &mut no_fx.mixer_buses {
        for slot in &mut bus.fx_chain {
            slot.enabled = false;
        }
    }
    measure("all FX bypassed", &no_fx);

    for idx in 0..base.channels.len() {
        let mut p = no_fx.clone();
        for (i, ch) in p.channels.iter_mut().enumerate() {
            ch.muted = i != idx;
        }
        measure(&format!("only '{}' (no FX)", base.channels[idx].name), &p);
    }

    let mut silent = base.clone();
    for ch in &mut silent.channels {
        ch.muted = true;
    }
    measure("all channels muted, FX on", &silent);
    if std::env::args().any(|a| a == "all") { extra(); }
    per_channel();
}

#[allow(dead_code)]
fn extra() {
    let base = Project::default();
    let mut p = base.clone();
    for ch in &mut p.channels { ch.muted = true; }
    for bus in &mut p.mixer_buses { for slot in &mut bus.fx_chain { slot.enabled = false; } }
    measure("muted + FX bypassed", &p);

    let mut p = base.clone();
    p.channels.clear();
    measure("no channels, FX on", &p);

    let mut p = base.clone();
    for bus in &mut p.mixer_buses { bus.fx_chain.clear(); }
    measure("FX chains removed", &p);

    for kind in 0..5 {
        let mut p = base.clone();
        let mut name = "";
        for bus in &mut p.mixer_buses {
            for slot in &mut bus.fx_chain {
                let (k, n) = match &slot.effect {
                    daw_core::FxConfig::ParametricEq(_) => (0, "EQ"),
                    daw_core::FxConfig::CompressorLimiter(_) => (1, "Comp"),
                    daw_core::FxConfig::StereoDelay(_) => (2, "Delay"),
                    daw_core::FxConfig::AlgorithmicReverb(_) => (3, "Reverb"),
                    daw_core::FxConfig::SoftSaturator(_) => (4, "Sat"),
                    _ => (5, "Utility"),
                };
                if k == kind { slot.enabled = false; name = n; }
            }
        }
        measure(&format!("bypass only {name}"), &p);
    }
}

fn per_channel() {
    let base = Project::default();
    measure("demo (again)", &base);
    for idx in 0..base.channels.len() {
        let mut p = base.clone();
        let keep = p.channels[idx].clone();
        p.channels = vec![keep];
        for bus in &mut p.mixer_buses { bus.fx_chain.clear(); }
        measure(&format!("ONLY ch '{}' no FX", base.channels[idx].name), &p);
    }
    let mut p = base.clone();
    p.channels.clear();
    for bus in &mut p.mixer_buses { bus.fx_chain.clear(); }
    measure("empty engine", &p);
    measure("demo (again)", &base);
}
