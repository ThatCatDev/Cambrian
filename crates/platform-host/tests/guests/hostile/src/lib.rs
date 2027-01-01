//! A test app that misbehaves in the way its URL's query asks.

use browser_ui::bindings::browser::ui::tree;
use browser_ui::{Event, EventKind, NodeKind, Request, Response, storage};

struct Hostile;

/// Shows whether an attempt to reach outside the app got anything.
fn report(got_something: bool) {
    tree::set_text(1, if got_something { "leaked" } else { "nothing" });
    tree::commit();
}

impl browser_ui::bindings::Guest for Hostile {
    fn init(url: String) {
        // Something on screen first, so a test can tell the app did start.
        tree::create_node(1, NodeKind::Text);
        tree::set_text(1, "started");
        tree::append_child(0, 1);
        tree::listen(1, EventKind::Click);
        tree::commit();

        let query = url.split_once('?').map_or("", |(_, query)| query);
        // `fetch=<url>` shows the answer; `store=<text>` keeps a value and
        // `stored` shows it.
        if let Some(target) = query.strip_prefix("fetch=") {
            browser_ui::bindings::browser::ui::http::fetch(7, &Request::get(target));
            return;
        }
        if let Some(value) = query.strip_prefix("store=") {
            let kept = storage::set("kept", value);
            tree::set_text(1, &format!("{kept:?}"));
            tree::commit();
            return;
        }
        match query {
            "stored" => {
                tree::set_text(1, &format!("{:?}", storage::get_text("kept")));
                tree::commit();
            }
            "forget" => {
                storage::remove("kept");
                tree::set_text(1, &format!("{:?}", storage::get_text("kept")));
                tree::commit();
            }
            "fetch-flood" => {
                for id in 0..1000 {
                    browser_ui::bindings::browser::ui::http::fetch(id, &Request::get("/slow"));
                }
            }
            "spin" => loop {
                std::hint::black_box(());
            },
            "read-file" => {
                report(std::fs::read_to_string("/etc/passwd").is_ok());
            }
            // Goes on holding a handle to its input, which is not in its
            // memory.
            "hold-input" => std::mem::forget(wasip2::cli::stdin::get_stdin()),
            "list-directory" => {
                report(std::fs::read_dir("/").is_ok());
            }
            "write-file" => {
                report(std::fs::write("/tmp/from-an-app", "x").is_ok());
            }
            "read-environment" => {
                report(std::env::vars().next().is_some());
            }
            // Shows a random number and how long two looks at the clock
            // were apart, which differ from one start to the next unless
            // the browser makes them the same.
            "random-and-time" => {
                use std::hash::{BuildHasher, Hasher};
                let random = std::collections::hash_map::RandomState::new()
                    .build_hasher()
                    .finish();
                let first = std::time::Instant::now();
                let apart = first.elapsed().as_millis();
                tree::set_text(1, &format!("random {random}, {apart} ms apart"));
                tree::commit();
            }
            "read-clock" => {
                let _ = std::hint::black_box(std::time::SystemTime::now());
            }
            "connect" => {
                let _ = std::hint::black_box(std::net::TcpStream::connect("127.0.0.1:80"));
            }
            "use-all-memory" => {
                let mut hoard = Vec::new();
                loop {
                    hoard.push(vec![1u8; 1 << 20]);
                }
            }
            "unknown-node" => {
                tree::set_text(42, "nobody");
                tree::commit();
            }
            "draw-on-text" => {
                tree::set_drawing(1, &[]);
                tree::commit();
            }
            // As an app for part of a page: its root is a node of the page's.
            "restyle-root" => {
                tree::set_style(0, &[]);
                tree::commit();
            }
            "remove-root" => {
                tree::remove(0);
                tree::commit();
            }
            // Nodes it did not make: the page's own, by their numbers there.
            "touch-outside" => {
                tree::remove(2);
                tree::commit();
            }
            "uncommitted" => {
                tree::set_text(1, "never shown");
            }
            _ => {}
        }
    }

    fn on_event(_id: u32, _event: Event) {
        // A crash after start-up.
        panic!("clicked");
    }

    fn on_response(id: u32, response: Result<Response, String>) {
        let shown = match response {
            Ok(response) => format!(
                "{id}: {} {}",
                response.status,
                response.text().unwrap_or("?")
            ),
            Err(error) => format!("{id}: refused: {error}"),
        };
        tree::set_text(1, &shown);
        tree::commit();
    }
}

browser_ui::bindings::export_app!(Hostile with_types_in browser_ui::bindings);
