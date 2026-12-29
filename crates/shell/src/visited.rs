//! Where the user has been: each address once, with its title, how often
//! it was visited and when last. The address bar suggests from it and the
//! history page lists it.
//!
//! It is kept in one file, a visit to a line: the count, the time and the
//! address and title, with tabs between. The file is written whole when
//! something changes, which at this size takes no time worth saving.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The most addresses remembered. Past this, the ones visited longest ago go.
const MAX_VISITS: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub count: u32,
    /// Seconds since 1970.
    pub last: u64,
}

#[derive(Default)]
pub struct Visited {
    /// Where it is kept, if anywhere.
    file: Option<PathBuf>,
    visits: Vec<Visit>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// An address without what every address has: the scheme and a leading
/// `www.`, which nobody types.
pub fn bare(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.strip_prefix("www.").unwrap_or(rest)
}

// Listing and forgetting are for the history page.
#[allow(dead_code)]
impl Visited {
    /// What `file` holds; nothing if it cannot be read. Changes are written back to it.
    pub fn load(file: PathBuf) -> Self {
        let visits = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(4, '\t');
                Some(Visit {
                    count: parts.next()?.parse().ok()?,
                    last: parts.next()?.parse().ok()?,
                    url: parts.next()?.to_owned(),
                    title: parts.next().unwrap_or_default().to_owned(),
                })
            })
            .take(MAX_VISITS)
            .collect();
        Self {
            file: Some(file),
            visits,
        }
    }

    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let mut text = String::new();
        for visit in &self.visits {
            text.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                visit.count, visit.last, visit.url, visit.title
            ));
        }
        if let Some(directory) = file.parent() {
            let _ = std::fs::create_dir_all(directory);
        }
        // Written whole or not at all.
        let arriving = file.with_extension("arriving");
        if std::fs::write(&arriving, text).is_ok() {
            let _ = std::fs::rename(arriving, file);
        }
    }

    /// The user went to `url`. Only addresses on the web are remembered.
    pub fn record(&mut self, url: &str) {
        self.record_at(url, now());
    }

    fn record_at(&mut self, url: &str, time: u64) {
        let on_the_web = url.starts_with("http://") || url.starts_with("https://");
        if !on_the_web || url.contains(['\t', '\n', '\r']) {
            return;
        }
        match self.visits.iter_mut().find(|visit| visit.url == url) {
            Some(visit) => {
                visit.count = visit.count.saturating_add(1);
                visit.last = time;
            }
            None => self.visits.push(Visit {
                url: url.to_owned(),
                title: String::new(),
                count: 1,
                last: time,
            }),
        }
        if self.visits.len() > MAX_VISITS {
            self.visits
                .sort_by_key(|visit| std::cmp::Reverse(visit.last));
            self.visits.truncate(MAX_VISITS);
        }
        self.save();
    }

    /// The page at `url` turned out to be called `title`.
    pub fn name(&mut self, url: &str, title: &str) {
        let title: String = title
            .chars()
            .map(|character| match character.is_control() {
                true => ' ',
                false => character,
            })
            .collect();
        if let Some(visit) = self.visits.iter_mut().find(|visit| visit.url == url)
            && visit.title != title
        {
            visit.title = title;
            self.save();
        }
    }

    /// Everything, most lately visited first.
    pub fn latest(&self) -> Vec<Visit> {
        let mut visits = self.visits.clone();
        visits.sort_by_key(|visit| std::cmp::Reverse(visit.last));
        visits
    }

    pub fn forget(&mut self, url: &str) {
        self.visits.retain(|visit| visit.url != url);
        self.save();
    }

    pub fn forget_all(&mut self) {
        self.visits.clear();
        self.save();
    }

    /// Up to `most` places to suggest for what has been typed, best first.
    /// Every word typed must be somewhere in the address or the title. An
    /// address that begins with what was typed comes before one that only
    /// contains it, and among those the more visited, then the more lately.
    pub fn suggest(&self, typed: &str, most: usize) -> Vec<Visit> {
        let typed = typed.trim().to_lowercase();
        let typed = bare(&typed).to_owned();
        if typed.is_empty() {
            return Vec::new();
        }
        let words: Vec<&str> = typed.split_whitespace().collect();
        let mut found: Vec<(bool, &Visit)> = self
            .visits
            .iter()
            .filter_map(|visit| {
                let address = bare(&visit.url).to_lowercase();
                let title = visit.title.to_lowercase();
                words
                    .iter()
                    .all(|word| address.contains(word) || title.contains(word))
                    .then(|| (address.starts_with(&typed), visit))
            })
            .collect();
        found.sort_by_key(|(begins, visit)| {
            (
                std::cmp::Reverse(*begins),
                std::cmp::Reverse(visit.count),
                std::cmp::Reverse(visit.last),
            )
        });
        found
            .into_iter()
            .take(most)
            .map(|(_, visit)| visit.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(visits: Vec<Visit>) -> Vec<String> {
        visits.into_iter().map(|visit| visit.url).collect()
    }

    #[test]
    fn an_address_is_remembered_once_however_often_it_is_visited() {
        let mut visited = Visited::default();
        visited.record_at("https://example.org/", 10);
        visited.record_at("https://example.org/", 20);
        visited.record_at("about:blank", 30);
        visited.record_at("file:///etc/passwd", 30);
        let all = visited.latest();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].count, all[0].last), (2, 20));
    }

    #[test]
    fn suggestions_match_the_address_or_the_title_and_put_the_likeliest_first() {
        let mut visited = Visited::default();
        visited.record_at("https://www.wikipedia.org/", 10);
        visited.record_at("https://en.wikipedia.org/wiki/Rust", 20);
        visited.record_at("https://en.wikipedia.org/wiki/Rust", 30);
        visited.record_at("https://news.example/", 40);
        visited.name("https://news.example/", "The Wiki Times");
        visited.record_at("https://other.example/", 50);

        // The one that begins with what was typed, whatever it has in front;
        // then the most visited; a title counts as well as an address.
        assert_eq!(
            urls(visited.suggest("wiki", 5)),
            [
                "https://www.wikipedia.org/",
                "https://en.wikipedia.org/wiki/Rust",
                "https://news.example/"
            ]
        );
        // What nobody types is not held against what was typed.
        assert_eq!(
            urls(visited.suggest("https://www.wiki", 5)),
            urls(visited.suggest("wiki", 5))
        );
        // Every word has to be there.
        assert_eq!(
            urls(visited.suggest("rust wikipedia", 5)),
            ["https://en.wikipedia.org/wiki/Rust"]
        );
        assert_eq!(visited.suggest("wiki", 1).len(), 1);
        assert!(visited.suggest("  ", 5).is_empty());
        assert!(visited.suggest("nowhere", 5).is_empty());
    }

    #[test]
    fn what_is_remembered_is_kept_in_its_file_and_forgotten_from_it() {
        let file = std::env::temp_dir().join(format!("browser-visited-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut visited = Visited::load(file.clone());
        visited.record("https://example.org/a");
        visited.record("https://example.org/b");
        visited.name("https://example.org/a", "A\ttitle\nwith breaks");

        let again = Visited::load(file.clone());
        let mut kept = again.latest();
        kept.sort_by(|a, b| a.url.cmp(&b.url));
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].title, "A title with breaks");

        let mut again = again;
        again.forget("https://example.org/a");
        assert_eq!(urls(Visited::load(file.clone()).latest()).len(), 1);
        again.forget_all();
        assert!(Visited::load(file.clone()).latest().is_empty());
        let _ = std::fs::remove_file(&file);
    }
}
