//! Measures the ways to get a running app onto better code, for the
//! experiment in docs/experiments/moving-to-better-code. One run a process:
//!
//!     moving <stay|move|replay|wait> <notes.wasm> <KiB of notes> <presses>
//!
//! The app is started, and its "Work" button pressed `presses` times, each
//! when the last is done with. `move` is what the browser does; `stay`
//! leaves the app on the quick compiler's code; `replay` starts it again on the better
//! code and tells it its session; `wait` starts it on the better code. It
//! prints one line of JSON, with times in milliseconds.

use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use platform_host::{AppHandle, AppUpdate, Event, NodeId, ROOT, Tree, code};

struct App {
    app: AppHandle,
    updates: Receiver<AppUpdate>,
    tree: Tree,
    /// The last notice, and when it came.
    notice: Option<(String, Instant)>,
    /// How it was moved, and when that was heard.
    moved: Option<(platform_host::Moved, Instant)>,
}

impl App {
    fn new(make: impl FnOnce(Box<dyn Fn(AppUpdate) + Send>) -> AppHandle) -> Self {
        let (sender, updates) = channel();
        let app = make(Box::new(move |update| drop(sender.send(update))));
        Self {
            app,
            updates,
            tree: Tree::new(),
            notice: None,
            moved: None,
        }
    }

    /// Hears the app until the end of the call it is in: how long it took.
    fn called(&mut self) -> u64 {
        loop {
            match self.updates.recv().expect("the app is there") {
                AppUpdate::Commit(batch) => self.tree.apply(batch).expect("a valid batch"),
                AppUpdate::Called(cost) => return cost.micros,
                AppUpdate::Notice(notice) => self.notice = Some((notice, Instant::now())),
                AppUpdate::Better(Ok(moved)) => self.moved = Some((moved, Instant::now())),
                AppUpdate::Better(Err(reason)) => panic!("the app stays: {reason}"),
                AppUpdate::Stopped(reason) => panic!("the app stopped: {reason}"),
                _ => {}
            }
        }
    }

    fn notices(&mut self) {
        while let Ok(update) = self.updates.try_recv() {
            if let AppUpdate::Notice(notice) = update {
                self.notice = Some((notice, Instant::now()));
            }
        }
    }

    fn find(&self, wanted: impl Fn(&platform_host::Node) -> bool) -> NodeId {
        let mut stack = vec![ROOT];
        while let Some(id) = stack.pop() {
            let node = self.tree.node(id).expect("it is in the tree");
            if wanted(node) {
                return id;
            }
            stack.extend(&node.children);
        }
        panic!("no such node");
    }

    fn button(&self, label: &str) -> NodeId {
        self.find(|node| {
            let semantics = node.semantics.as_ref();
            semantics.is_some_and(|semantics| semantics.label.as_deref() == Some(label))
        })
    }

    fn press(&mut self, button: NodeId) -> u64 {
        self.app.send_event(button, Event::Click);
        self.called()
    }
}

fn median(times: &[u64]) -> f64 {
    let mut times = times.to_vec();
    times.sort_unstable();
    times
        .get(times.len() / 2)
        .map_or(0.0, |&at| at as f64 / 1e3)
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, mode, path, kib, presses] = &arguments[..] else {
        panic!("moving <stay|move|replay|wait> <app> <KiB> <presses>");
    };
    let presses: usize = presses.parse().expect("a number of presses");
    let bytes = std::fs::read(path).expect("the app is there");
    let url = format!("http://localhost/notes.wasm?kib={kib}");
    match mode.as_str() {
        "stay" | "replay" => {
            code::start_quickly_from(0);
            code::move_running_apps(false);
        }
        "move" => code::start_quickly_from(0),
        "wait" => code::start_quickly_from(usize::MAX),
        _ => panic!("no such mode"),
    }
    // A replay can be put off until the app has more to be told.
    let after = std::env::var("AFTER").map_or(0, |after| after.parse().expect("a number"));
    let (sender, compiled) = channel();
    code::on_compiled(move |key, code| drop(sender.send((key, code))));

    let began = Instant::now();
    let since = |at: Instant| (at - began).as_secs_f64() * 1e3;
    let mut app = App::new(|host| platform_host::start(bytes.clone(), url.clone(), host));
    app.called();
    let first = since(Instant::now());
    let work = app.button("Work");

    let (mut slow, mut fast) = (Vec::new(), Vec::new());
    // When the app was on better code, and how long it was away for.
    let (mut changed, mut away) = (None, None);
    let mut marks = Vec::new();
    for press in 1..=presses {
        let took = app.press(work);
        let better = mode == "wait" || changed.is_some() || app.moved.is_some();
        if better { &mut fast } else { &mut slow }.push(took);
        if mode == "move"
            && changed.is_none()
            && let Some((moved, at)) = &app.moved
        {
            away = Some(moved.micros as f64 / 1e3);
            changed = Some((since(*at), press));
        }
        if mode == "replay"
            && changed.is_none()
            && press >= after
            && let Ok((key, code)) = compiled.try_recv()
        {
            let asked = Instant::now();
            app.app.ask_session();
            let session = loop {
                if let Ok(AppUpdate::Session(session)) = app.updates.recv() {
                    break session;
                }
            };
            let Some(session) = session else {
                panic!("the session is too large to be replayed");
            };
            code::offer(key, code);
            app = App::new(|host| {
                let (bytes, url) = (bytes.clone(), url.clone());
                platform_host::start_from_session(bytes, url, host, *session, false)
            });
            // The calls told again, until it says that is done.
            for _ in 0..=press {
                app.called();
            }
            while app.notice.is_none() {
                app.notices();
            }
            away = Some(asked.elapsed().as_secs_f64() * 1e3);
            changed = Some((since(Instant::now()), press));
        }
        if [10, 100, 300, 1000, 3000].contains(&press) {
            marks.push(format!("\"{press}\":{:.0}", since(Instant::now())));
        }
    }
    let total = since(Instant::now());
    app.press(app.button("Light"));
    app.press(app.button("Check"));
    let says = app.find(|node| node.text.starts_with("sum "));
    assert!(
        changed.is_some() || matches!(mode.as_str(), "stay" | "wait"),
        "the presses were over before the better code came: ask for more"
    );
    let (changed, at_press) = changed.unwrap_or((0.0, 0));
    println!(
        "{{\"mode\":\"{mode}\",\"kib\":{kib},\"first\":{first:.0},\"changed\":{changed:.0},\
         \"at_press\":{at_press},\"away\":{:.3},\"slow_ms\":{:.3},\"fast_ms\":{:.3},\
         \"total\":{total:.0},\"marks\":{{{}}},\"end\":\"{}\"}}",
        away.unwrap_or(0.0),
        median(&slow),
        median(&fast),
        marks.join(","),
        app.tree.node(says).expect("it is there").text,
    );
}
