//! A test app that misbehaves in the way its URL's query asks.

use browser_ui::bindings::browser::ui::tree;
use browser_ui::{Event, EventKind, NodeKind};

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

        match url.split_once('?').map_or("", |(_, query)| query) {
            "spin" => loop {
                std::hint::black_box(());
            },
            "read-file" => {
                report(std::fs::read_to_string("/etc/passwd").is_ok());
            },
            "list-directory" => {
                report(std::fs::read_dir("/").is_ok());
            },
            "write-file" => {
                report(std::fs::write("/tmp/from-an-app", "x").is_ok());
            },
            "read-environment" => {
                report(std::env::vars().next().is_some());
            },
            "read-clock" => {
                let _ = std::hint::black_box(std::time::SystemTime::now());
            },
            "connect" => {
                let _ = std::hint::black_box(std::net::TcpStream::connect("127.0.0.1:80"));
            },
            "use-all-memory" => {
                let mut hoard = Vec::new();
                loop {
                    hoard.push(vec![1u8; 1 << 20]);
                }
            },
            "unknown-node" => {
                tree::set_text(42, "nobody");
                tree::commit();
            },
            "uncommitted" => {
                tree::set_text(1, "never shown");
            },
            _ => {},
        }
    }

    fn on_event(_id: u32, _event: Event) {
        // A crash after start-up.
        panic!("clicked");
    }
}

browser_ui::bindings::export_app!(Hostile with_types_in browser_ui::bindings);
