//! What opening an app's state up costs (`platform_host::movable`), for the
//! experiment in docs/experiments/moving-to-better-code:
//!
//!     opening <app.wasm>...
//!
//! Sizes in bytes, times in milliseconds, each the median of five.

use std::time::Instant;
use wasmtime::component::Component;
use wasmtime::{Config, Engine, Strategy};

fn median<T>(mut run: impl FnMut() -> T) -> f64 {
    let mut times: Vec<f64> = (0..5)
        .map(|_| {
            let began = Instant::now();
            drop(run());
            began.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[2]
}

fn main() {
    // As the browser sets them up (`compilers` in src/runtime.rs).
    let engine = |strategy| {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.strategy(strategy);
        Engine::new(&config).expect("the configuration is valid")
    };
    let (quick, best) = (engine(Strategy::Winch), engine(Strategy::Cranelift));
    println!("| app | size | added | opening | quick | quick, opened | best | best, opened |");
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for path in std::env::args().skip(1) {
        let app = std::fs::read(&path).expect("the app is there");
        let (opened, _) = platform_host::movable::movable(&app).expect("it can be moved");
        let compile = |engine: &Engine, app: &[u8]| {
            median(|| Component::from_binary(engine, app).expect("it compiles"))
        };
        println!(
            "| {} | {} | {} | {:.1} | {:.0} | {:.0} | {:.0} | {:.0} |",
            path.rsplit('/').next().unwrap_or_default(),
            app.len(),
            opened.len() - app.len(),
            median(|| platform_host::movable::movable(&app)),
            compile(&quick, &app),
            compile(&quick, &opened),
            compile(&best, &app),
            compile(&best, &opened),
        );
    }
}
