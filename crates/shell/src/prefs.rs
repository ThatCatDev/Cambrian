//! What the user has chosen and kept: the home page, who searches, how
//! large each site is shown, and the pages marked to come back to.
//!
//! All of it is in one file, a thing to a line with tabs between its
//! parts: `home`, `search`, `zoom` with a site and a size, `bookmark` with
//! an address and a title, and `flag` with the name of something being
//! tried out and `on` or `off`. It is written whole when something changes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::flags;

/// Who can be asked to search: a name, and the address that what is
/// searched for is added to.
pub const SEARCHERS: [(&str, &str); 4] = [
    ("Google", "https://www.google.com/search?q="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("Brave", "https://search.brave.com/search?q="),
];

/// The most bookmarks and sized sites kept.
const MAX_KEPT: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

pub struct Prefs {
    file: Option<PathBuf>,
    home: String,
    /// Which of [`SEARCHERS`].
    searcher: usize,
    zoom: BTreeMap<String, f32>,
    bookmarks: Vec<Bookmark>,
    /// The flags chosen otherwise than they usually are, and how.
    flags: BTreeMap<&'static str, bool>,
    /// The flags the command line set for this run. They are not kept.
    flags_for_now: BTreeMap<&'static str, bool>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            file: None,
            home: crate::HOME_URL.to_owned(),
            searcher: 0,
            zoom: BTreeMap::new(),
            bookmarks: Vec::new(),
            flags: BTreeMap::new(),
            flags_for_now: BTreeMap::new(),
        }
    }
}

/// One line's worth: no tabs or line breaks.
fn plain(text: &str) -> String {
    text.chars()
        .map(|character| match character.is_control() {
            true => ' ',
            false => character,
        })
        .collect()
}

impl Prefs {
    /// What `file` holds; the usual choices for whatever it does not say.
    pub fn load(file: PathBuf) -> Self {
        let mut prefs = Self::read(&std::fs::read_to_string(&file).unwrap_or_default());
        prefs.file = Some(file);
        prefs
    }

    fn read(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let mut parts = line.splitn(3, '\t');
            match (parts.next(), parts.next(), parts.next()) {
                (Some("home"), Some(url), _) if !url.trim().is_empty() => {
                    prefs.home = url.trim().to_owned();
                }
                // How the see-through bar was kept before there were flags.
                (Some("glass"), Some("on"), _) => prefs.choose(flags::SEE_THROUGH_BAR, true),
                (Some("flag"), Some(name), Some(setting @ ("on" | "off"))) => {
                    // One that is no longer tried out is forgotten.
                    if let Some(flag) = flags::named(name) {
                        prefs.choose(flag.name, setting == "on");
                    }
                }
                (Some("search"), Some(name), _) => {
                    let named = SEARCHERS.iter().position(|(known, _)| *known == name);
                    prefs.searcher = named.unwrap_or(0);
                }
                (Some("zoom"), Some(site), Some(size)) => {
                    let size = size
                        .parse::<f32>()
                        .ok()
                        .filter(|size| (0.25..=5.0).contains(size));
                    if let (Some(size), true) = (size, prefs.zoom.len() < MAX_KEPT) {
                        prefs.zoom.insert(site.to_owned(), size);
                    }
                }
                (Some("bookmark"), Some(url), title) if prefs.bookmarks.len() < MAX_KEPT => {
                    prefs.bookmarks.push(Bookmark {
                        url: url.to_owned(),
                        title: title.unwrap_or_default().to_owned(),
                    });
                }
                _ => {}
            }
        }
        prefs
    }

    fn written(&self) -> String {
        let mut text = format!(
            "home\t{}\nsearch\t{}\n",
            self.home, SEARCHERS[self.searcher].0
        );
        for (name, on) in &self.flags {
            let setting = if *on { "on" } else { "off" };
            text.push_str(&format!("flag\t{name}\t{setting}\n"));
        }
        for (site, size) in &self.zoom {
            text.push_str(&format!("zoom\t{site}\t{size}\n"));
        }
        for bookmark in &self.bookmarks {
            text.push_str(&format!("bookmark\t{}\t{}\n", bookmark.url, bookmark.title));
        }
        text
    }

    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        if let Some(directory) = file.parent() {
            let _ = std::fs::create_dir_all(directory);
        }
        let arriving = file.with_extension("arriving");
        if std::fs::write(&arriving, self.written()).is_ok() {
            let _ = std::fs::rename(arriving, file);
        }
    }

    pub fn home(&self) -> &str {
        &self.home
    }

    /// Makes `url` the home page. Nothing changes if it is empty.
    pub fn set_home(&mut self, url: &str) {
        let url = plain(url.trim());
        if !url.is_empty() && url != self.home {
            self.home = url;
            self.save();
        }
    }

    /// Whether the flag called `name` is on: as the command line set it for
    /// this run, or as it was chosen, or as it usually is. One that is not
    /// in [`FLAGS`] is off.
    pub fn flag(&self, name: &str) -> bool {
        let chosen = self.flags_for_now.get(name).or(self.flags.get(name));
        let usual = || flags::named(name).is_some_and(|flag| flag.usual);
        chosen.copied().unwrap_or_else(usual)
    }

    /// Whether the flag called `name` was chosen otherwise than it usually
    /// is, or set by the command line.
    pub fn flag_is_changed(&self, name: &str) -> bool {
        self.flags.contains_key(name) || self.flags_for_now.contains_key(name)
    }

    /// Switches the flag called `name`, and keeps the choice. Choosing by
    /// hand also ends what the command line said of it.
    pub fn set_flag(&mut self, name: &str, on: bool) {
        let Some(flag) = flags::named(name) else {
            return;
        };
        let was = self.flags.get(flag.name).copied();
        self.flags_for_now.remove(flag.name);
        self.choose(flag.name, on);
        if was != self.flags.get(flag.name).copied() {
            self.save();
        }
    }

    /// Switches a flag for this run only, as the command line asks.
    pub fn set_flag_for_now(&mut self, name: &'static str, on: bool) {
        self.flags_for_now.insert(name, on);
    }

    /// Puts every flag back to how it usually is.
    pub fn reset_flags(&mut self) {
        self.flags_for_now.clear();
        if !self.flags.is_empty() {
            self.flags.clear();
            self.save();
        }
    }

    /// Only a choice that differs from the usual is kept, so that a flag
    /// that becomes usual reaches everyone who did not choose.
    fn choose(&mut self, name: &'static str, on: bool) {
        match flags::named(name) {
            Some(flag) if flag.usual != on => self.flags.insert(name, on),
            _ => self.flags.remove(name),
        };
    }

    /// Whether the bar lets what is behind the window show through.
    pub fn glass(&self) -> bool {
        self.flag(flags::SEE_THROUGH_BAR)
    }

    pub fn set_glass(&mut self, glass: bool) {
        self.set_flag(flags::SEE_THROUGH_BAR, glass);
    }

    pub fn searcher(&self) -> usize {
        self.searcher
    }

    /// The address that what is searched for is added to.
    pub fn search_url(&self) -> &'static str {
        SEARCHERS[self.searcher].1
    }

    pub fn set_searcher(&mut self, which: usize) {
        if which < SEARCHERS.len() && which != self.searcher {
            self.searcher = which;
            self.save();
        }
    }

    /// How many times its usual size `site` is shown.
    pub fn zoom(&self, site: &str) -> f32 {
        self.zoom.get(site).copied().unwrap_or(1.0)
    }

    /// Shows `site` at `size` from now on. Its usual size is not kept.
    pub fn set_zoom(&mut self, site: &str, size: f32) {
        if site.is_empty() || site.contains(['\t', '\n', '\r']) || self.zoom(site) == size {
            return;
        }
        if (size - 1.0).abs() < 0.001 {
            self.zoom.remove(site);
        } else if self.zoom.len() < MAX_KEPT || self.zoom.contains_key(site) {
            self.zoom.insert(site.to_owned(), size);
        }
        self.save();
    }

    /// The sites shown at other than their usual size, with the size.
    pub fn zoomed(&self) -> Vec<(String, f32)> {
        self.zoom
            .iter()
            .map(|(site, size)| (site.clone(), *size))
            .collect()
    }

    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.bookmarks
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|bookmark| bookmark.url == url)
    }

    /// Marks the page at `url`, or takes its mark away. Returns whether
    /// it is marked now.
    pub fn toggle_bookmark(&mut self, url: &str, title: &str) -> bool {
        if url.is_empty() || url.contains(['\t', '\n', '\r']) {
            return false;
        }
        let marked = match self.is_bookmarked(url) {
            true => {
                self.bookmarks.retain(|bookmark| bookmark.url != url);
                false
            }
            false if self.bookmarks.len() < MAX_KEPT => {
                self.bookmarks.push(Bookmark {
                    url: url.to_owned(),
                    title: plain(title),
                });
                true
            }
            false => false,
        };
        self.save();
        marked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_chosen_is_written_down_and_read_back() {
        let file = std::env::temp_dir().join(format!("browser-prefs-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut prefs = Prefs::load(file.clone());
        assert_eq!((prefs.home(), prefs.searcher()), (crate::HOME_URL, 0));

        prefs.set_home(" https://example.org/start ");
        prefs.set_searcher(1);
        prefs.set_zoom("example.org", 1.25);
        prefs.set_zoom("other.example", 0.9);
        // Back at its usual size, a site is no longer kept.
        prefs.set_zoom("other.example", 1.0);
        assert!(prefs.toggle_bookmark("https://example.org/a", "A\tpage"));
        assert!(prefs.toggle_bookmark("https://example.org/b", "B"));
        assert!(!prefs.toggle_bookmark("https://example.org/b", "B"));

        let again = Prefs::load(file.clone());
        assert_eq!(again.home(), "https://example.org/start");
        assert_eq!(again.search_url(), "https://duckduckgo.com/?q=");
        assert_eq!(again.zoomed(), [("example.org".to_owned(), 1.25)]);
        assert_eq!(again.zoom("other.example"), 1.0);
        let kept = Bookmark {
            url: "https://example.org/a".into(),
            title: "A page".into(),
        };
        assert_eq!(again.bookmarks(), [kept]);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_see_through_bar_is_kept_only_when_asked_for() {
        let mut prefs = Prefs::default();
        assert!(!prefs.glass());
        assert!(!prefs.written().contains("flag"));
        prefs.set_glass(true);
        assert!(prefs.written().contains("flag\tsee-through-bar\ton\n"));
        assert!(Prefs::read(&prefs.written()).glass());
        // As it was kept before there were flags.
        assert!(Prefs::read("glass\ton\n").glass());
        assert!(!Prefs::read("glass\tperhaps\n").glass());
    }

    #[test]
    fn a_flag_is_kept_only_where_it_differs_from_the_usual() {
        use crate::flags::SEE_THROUGH_BAR as BAR;

        let mut prefs = Prefs::default();
        assert!(!prefs.flag(BAR) && !prefs.flag_is_changed(BAR));
        prefs.set_flag(BAR, true);
        assert!(prefs.flag(BAR) && prefs.flag_is_changed(BAR));
        // Back as it usually is, nothing is written of it.
        prefs.set_flag(BAR, false);
        assert!(!prefs.flag_is_changed(BAR));
        assert!(!prefs.written().contains("flag"));

        // The command line's word is for the run, and is not written.
        prefs.set_flag_for_now(BAR, true);
        assert!(prefs.flag(BAR) && prefs.flag_is_changed(BAR));
        assert!(!prefs.written().contains("flag"));
        // A choice made by hand ends it.
        prefs.set_flag(BAR, false);
        assert!(!prefs.flag(BAR));
        prefs.set_flag(BAR, true);
        prefs.reset_flags();
        assert!(!prefs.flag(BAR) && !prefs.flag_is_changed(BAR));

        // One that is not tried out any more is off, and is forgotten.
        let old = Prefs::read("flag\tgone-now\ton\nflag\tsee-through-bar\tperhaps\n");
        assert!(!old.flag("gone-now") && !old.flag(BAR));
        assert!(!old.written().contains("flag"));
        prefs.set_flag("gone-now", true);
        assert!(!prefs.flag("gone-now"));
    }

    #[test]
    fn what_the_file_says_wrongly_is_passed_over() {
        let prefs =
            Prefs::read("home\t\nsearch\tNobody\nzoom\ta.example\t900\nzoom\tb.example\nrubbish\n");
        assert_eq!((prefs.home(), prefs.searcher()), (crate::HOME_URL, 0));
        assert!(prefs.zoomed().is_empty());
    }
}
