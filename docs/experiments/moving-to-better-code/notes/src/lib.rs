//! A made-up notebook for the experiment: it holds as many notes as its
//! address asks for (`?kib=2048`), and has two buttons. "Work" turns a page
//! of notes into HTML, colours the code in them, reads some SQL and runs a
//! script; "Light" only counts. A line of text holds a sum over everything
//! done so far and, on "Check", over all notes, so that two runs told the
//! same can be compared.

use browser_ui::prelude::*;
use regex::Regex;

struct Notes {
    notes: Vec<String>,
    keywords: Regex,
    engine: rhai::Engine,
    script: rhai::AST,
    pressed: u64,
    worked: u64,
    sum: u64,
    /// A mutable float and a boxed closure: state of other shapes.
    mean: f64,
    step: Box<dyn Fn(u64, u64) -> u64>,
}

fn hash(sum: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(sum ^ 0xcbf2_9ce4_8422_2325, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    })
}

fn note(number: usize) -> String {
    format!(
        "# Note {number}\n\nSome *text* with a [link](/{number}), `code` and **weight**.\n\n\
         - one\n- two\n  - nested {number}\n\n| a | b |\n|---|---|\n| {number} | 2 |\n\n\
         ```\nfn work_{number}(x: u32) -> u32 {{ let y = x * {number}; return y; }}\n```\n\n\
         > A quotation, number {number}, that goes on for a little while.\n"
    )
}

impl Notes {
    fn new(url: &str) -> Self {
        let kib: usize = url
            .rsplit_once("kib=")
            .and_then(|(_, kib)| kib.parse().ok())
            .unwrap_or(256);
        let mut notes = Vec::new();
        let mut size = 0;
        while size < kib << 10 || notes.len() < 64 {
            let note = note(notes.len());
            size += note.len();
            notes.push(note);
        }
        let engine = rhai::Engine::new();
        let script = engine
            .compile("let a = 0; let b = 1; for i in 0..400 { let c = (a + b) % 1000003; a = b; b = c; } a")
            .expect("the script is right");
        Self {
            notes,
            keywords: Regex::new(r"\b(fn|let|return|u32)\b|\d+|[*+;=]").expect("so is this"),
            engine,
            script,
            pressed: 0,
            worked: 0,
            sum: 0,
            mean: 0.0,
            step: Box::new(|a, b| a.rotate_left(5) ^ b),
        }
    }

    fn work(&mut self) {
        self.worked += 1;
        let first = self.worked as usize * 7 % self.notes.len();
        let mut html = String::new();
        for at in 0..24 {
            let at = (first + at) % self.notes.len();
            let note = &self.notes[at];
            let parser = pulldown_cmark::Parser::new_ext(note, pulldown_cmark::Options::all());
            pulldown_cmark::html::push_html(&mut html, parser);
        }
        let html = self.keywords.replace_all(&html, "<b>$0</b>");
        let sql = format!(
            "SELECT a, sum(b) FROM notes JOIN tags ON notes.id = tags.note WHERE a > {} GROUP BY a ORDER BY 2 DESC",
            self.worked
        );
        let parsed = sqlparser::parser::Parser::parse_sql(
            &sqlparser::dialect::GenericDialect {},
            &sql,
        );
        let ran = self.engine.eval_ast::<i64>(&self.script).unwrap_or(-1);
        let json = serde_json::json!({ "sql": format!("{parsed:?}"), "ran": ran }).to_string();
        self.mean = self.mean * 0.75 + html.len() as f64 * 0.25;
        self.sum = (self.step)(self.sum, hash(ran as u64, html.as_bytes()));
        self.sum = (self.step)(self.sum, hash(self.mean.to_bits(), json.as_bytes()));
        // What is worked on is changed, so that the state is not only what
        // the start made.
        self.notes[first].push_str(&format!("\nRead {} times.\n", self.worked));
    }
}

fn button(
    name: &str,
    press: impl Fn(&mut Notes, &mut Context) + 'static,
) -> Element<Notes> {
    div()
        .role(Role::Button)
        .label(name)
        .p_xy(12.0, 6.0)
        .on_click(press)
        .child(text(name))
}

impl Render for Notes {
    fn render(&mut self) -> Element<Self> {
        div()
            .flex_col()
            .gap(8.0)
            .child(button("Work", |this, cx| {
                this.work();
                cx.notify();
            }))
            .child(button("Light", |this, cx| {
                this.pressed += 1;
                cx.notify();
            }))
            .child(button("Check", |this, cx| {
                for note in &this.notes {
                    this.sum = hash(this.sum, note.as_bytes());
                }
                cx.notify();
            }))
            .child(text(format!(
                "sum {:016x} worked {} pressed {} mean {}",
                self.sum, self.worked, self.pressed, self.mean
            )))
            .children((0..40).map(|row| {
                let at = (self.worked as usize + row) % self.notes.len();
                let title = self.notes[at].lines().next().unwrap_or_default();
                text(title.to_owned())
            }))
    }
}

browser_ui::app!(Notes, |url| Notes::new(&url));
