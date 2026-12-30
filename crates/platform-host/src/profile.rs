//! Where an app's time goes.
//!
//! While an app is profiled, the clock that bounds its calls ticks about
//! every millisecond instead of every tenth of a second, and at each tick
//! that finds the app running, the calls it is in are noted. That makes
//! two things: a tree of the app's functions with the time found in each
//! ([`Profile`]), which the tools draw, and the same samples as a file
//! in the format the Firefox Profiler opens.
//!
//! A sample is taken where the app's code looks at the clock, which is as
//! it enters a function and each time round a loop, and only while its
//! own code runs: time it spends waiting, or in the browser on its
//! behalf, is not seen.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wasmtime::component::Component;
use wasmtime::{AsContext, Engine, GuestProfiler};

/// How often a profiled app is sampled, near enough.
pub(crate) const SAMPLE: Duration = Duration::from_millis(1);
/// The most samples in one profile. Past it, the rest is not sampled.
const MAX_SAMPLES: u32 = 200_000;
/// The most places in the tree, and how deep a stack is followed.
const MAX_FRAMES: usize = 20_000;
const MAX_DEPTH: usize = 96;
/// The longest stretch one sample stands for: an app that was not
/// running is not found to have been busy all the while.
const MAX_STRETCH: Duration = Duration::from_millis(20);
/// The largest file of samples passed on.
const MAX_FILE: usize = 48 << 20;

/// How many apps in this process are being profiled. The clock ticks
/// fast while there are any.
static PROFILED: AtomicUsize = AtomicUsize::new(0);

/// How long the clock waits between ticks just now.
pub(crate) fn tick() -> Duration {
    match PROFILED.load(Ordering::Relaxed) {
        0 => crate::runtime::TICK,
        _ => SAMPLE,
    }
}

/// Where an app's time went while it was profiled.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    /// How many times the app was found running.
    pub samples: u32,
    /// How long it was profiled for, in microseconds.
    pub lasted: u64,
    /// The app's functions as they called each other, each after the one
    /// that called it.
    pub frames: Vec<ProfileFrame>,
    /// Whether it ran for longer than is sampled.
    pub cut: bool,
    /// The samples as a file the Firefox Profiler opens, or nothing if
    /// that could not be made or is too large.
    pub file: Vec<u8>,
}

/// A function, as called from one place.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProfileFrame {
    pub name: String,
    /// The one that called it, or none for where the browser called in.
    pub parent: Option<u32>,
    /// Microseconds found in the function itself.
    pub own: u64,
    /// Microseconds found in it and in what it called.
    pub total: u64,
}

/// Samples an app while it runs.
pub(crate) struct Profiler {
    /// What takes the samples, and makes the file of them.
    sampler: Option<GuestProfiler>,
    /// How long each sample stands for, in microseconds, in order.
    stretches: Vec<u32>,
    cut: bool,
    began: Instant,
    last: Instant,
}

impl Profiler {
    pub fn new(engine: &Engine, component: &Component) -> Self {
        PROFILED.fetch_add(1, Ordering::Relaxed);
        let sampler =
            GuestProfiler::new_component(engine, "app", SAMPLE, component.clone(), []).ok();
        let now = Instant::now();
        Self {
            sampler,
            stretches: Vec::new(),
            cut: false,
            began: now,
            last: now,
        }
    }

    /// A call into the app begins: what came before it is not its time.
    pub fn call_begins(&mut self) {
        self.last = Instant::now();
    }

    /// Notes where the app is.
    pub fn sample(&mut self, store: impl AsContext) {
        let stretch = self.last.elapsed().min(MAX_STRETCH);
        if self.stretches.len() >= MAX_SAMPLES as usize {
            self.cut = true;
        } else if let Some(sampler) = &mut self.sampler {
            sampler.sample(&store, stretch);
            self.stretches.push(stretch.as_micros() as u32);
        }
        // The time taken to note it is not the app's.
        self.last = Instant::now();
    }

    /// What was found.
    pub fn finish(mut self) -> Profile {
        let mut profile = Profile {
            samples: self.stretches.len() as u32,
            lasted: self.began.elapsed().as_micros() as u64,
            cut: self.cut,
            ..Profile::default()
        };
        let mut file = Vec::new();
        if let Some(sampler) = self.sampler.take()
            && sampler.finish(&mut file).is_ok()
        {
            profile.frames = tree(&file, &self.stretches).unwrap_or_default();
            if file.len() <= MAX_FILE {
                profile.file = file;
            }
        }
        profile
    }
}

impl Drop for Profiler {
    fn drop(&mut self) {
        PROFILED.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The tree of functions in a file of samples, with the time each sample
/// stands for added up. The file is the sampler's own, in the Firefox
/// Profiler's format: each sample names a stack, each stack the one below
/// it and a frame, each frame a function, each function its name.
fn tree(file: &[u8], stretches: &[u32]) -> Option<Vec<ProfileFrame>> {
    let file: serde_json::Value = serde_json::from_slice(file).ok()?;
    let thread = file.get("threads")?.get(0)?;
    let column = |table: &str, column: &str| thread.get(table)?.get(column)?.as_array();
    let sampled = column("samples", "stack")?;
    let below = column("stackTable", "prefix")?;
    let frame_of = column("stackTable", "frame")?;
    let function_of = column("frameTable", "func")?;
    let name_of = column("funcTable", "name")?;
    let strings = thread.get("stringArray")?.as_array()?;
    let index = |value: &serde_json::Value| value.as_u64().map(|index| index as usize);

    let mut frames: Vec<ProfileFrame> = Vec::new();
    let mut children: HashMap<(Option<u32>, String), u32> = HashMap::new();
    // Where each of the file's stacks is in the tree, once it is known.
    let mut placed: Vec<Option<Option<u32>>> = vec![None; below.len()];
    for (stack, stretch) in sampled.iter().zip(stretches) {
        let micros = u64::from(*stretch);
        // From the innermost stack out to one that is placed, or the top.
        let mut chain = Vec::new();
        let mut next = index(stack);
        let mut parent = None;
        while let Some(stack) = next {
            if let Some(Some(at)) = placed.get(stack)? {
                parent = Some(*at);
                break;
            }
            if chain.len() >= MAX_DEPTH || matches!(placed.get(stack)?, Some(None)) {
                break;
            }
            chain.push(stack);
            next = index(below.get(stack)?);
        }
        // Then inwards from there, placing each.
        for stack in chain.into_iter().rev() {
            let function = index(function_of.get(index(frame_of.get(stack)?)?)?)?;
            let name = strings.get(index(name_of.get(function)?)?)?.as_str()?;
            let name = format!("{:#}", rustc_demangle::demangle(name));
            let at = match children.get(&(parent, name.clone())) {
                Some(at) => *at,
                None if frames.len() >= MAX_FRAMES => {
                    // No room: what is under here counts for its caller.
                    placed[stack] = Some(None);
                    break;
                }
                None => {
                    let at = frames.len() as u32;
                    children.insert((parent, name.clone()), at);
                    frames.push(ProfileFrame {
                        name,
                        parent,
                        own: 0,
                        total: 0,
                    });
                    at
                }
            };
            placed[stack] = Some(Some(at));
            parent = Some(at);
        }
        // The time is the innermost function's own, and part of the
        // total of each one around it.
        if let Some(innermost) = parent {
            frames[innermost as usize].own += micros;
        }
        while let Some(at) = parent {
            frames[at as usize].total += micros;
            parent = frames[at as usize].parent;
        }
    }
    Some(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_samples_is_added_up_into_a_tree_of_functions() {
        // on-event calls draw, which calls measure; draw is found at two
        // places in its code, which are the one function.
        let file = serde_json::json!({ "threads": [{
            "samples": { "stack": [2, 3, 1, 4, null] },
            "stackTable": { "prefix": [null, 0, 1, 0, 3], "frame": [0, 1, 2, 3, 2] },
            "frameTable": { "func": [0, 1, 2, 1] },
            "funcTable": { "name": [1, 2, 3] },
            "stringArray": ["app.wasm", "on-event", "_ZN3app4draw17h0123456789abcdefE", "measure"],
        }]});
        let file = serde_json::to_vec(&file).unwrap();
        let frames = tree(&file, &[1000, 500, 250, 100, 7]).unwrap();
        let said: Vec<_> = frames
            .iter()
            .map(|frame| (frame.name.as_str(), frame.parent, frame.own, frame.total))
            .collect();
        assert_eq!(
            said,
            [
                ("on-event", None, 0, 1850),
                ("app::draw", Some(0), 750, 1850),
                ("measure", Some(1), 1100, 1100),
            ]
        );
        // What is not such a file makes no tree, and nothing worse.
        assert_eq!(tree(b"{}", &[1]), None);
        assert_eq!(tree(b"not json", &[1]), None);
    }
}
