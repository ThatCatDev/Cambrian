//! What is being tried out, and can be switched on or off at
//! `cambrian://flags`.
//!
//! A flag is something the browser can do that is not yet how it is for
//! everyone. Each is listed here once. Code asks [`Prefs::flag`] whether one
//! is on, and never keeps the answer: a flag can change while the browser
//! runs.
//!
//! Only a choice that differs from a flag's usual setting is kept. So when a
//! flag becomes usual, everyone who never touched it gets it, and a flag
//! that is taken out of this list is forgotten the next time the choices are
//! written.
//!
//! [`Prefs::flag`]: crate::prefs::Prefs::flag

/// The address of the page that lists them.
pub const ADDRESS: &str = "cambrian://flags";

/// The start of every address that is the browser's own. Such an address is
/// never fetched or handed to an engine, and only what is typed opens one.
pub const OWN_ADDRESSES: &str = "cambrian:";

pub struct Flag {
    /// What it is called in the file of choices and on the command line.
    pub name: &'static str,
    /// What it is called on the page.
    pub title: &'static str,
    /// What switching it on does, in a sentence or two.
    pub about: &'static str,
    /// Whether it is on for someone who has not chosen.
    pub usual: bool,
}

/// The bar lets what is behind the window show through.
pub const SEE_THROUGH_BAR: &str = "see-through-bar";

pub const FLAGS: [Flag; 1] = [Flag {
    name: SEE_THROUGH_BAR,
    title: "See-through bar",
    about: "The bar lets what is behind the window show through, tinted by the page. \
            Where the system cannot do that, the bar stays solid.",
    usual: false,
}];

/// The flag called `name`, if there is one.
pub fn named(name: &str) -> Option<&'static Flag> {
    FLAGS.iter().find(|flag| flag.name == name)
}

/// Whether `typed` is the address of the page of flags.
pub fn is_address(typed: &str) -> bool {
    let typed = typed.trim().to_ascii_lowercase();
    typed.strip_suffix('/').unwrap_or(&typed) == ADDRESS
}

/// Whether `url` is one of the browser's own addresses, which no page is
/// fetched for.
pub fn is_own(url: &str) -> bool {
    url.trim_start()
        .get(..OWN_ADDRESSES.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(OWN_ADDRESSES))
}

/// What `--flag=` on the command line asks for: `name` or `name=on` switches
/// one on for this run, `name=off` switches it off. Nothing, if there is no
/// such flag or the setting is neither.
pub fn asked(argument: &str) -> Option<(&'static str, bool)> {
    let (name, setting) = argument.split_once('=').unwrap_or((argument, "on"));
    let on = match setting {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    Some((named(name)?.name, on))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_has_a_name_of_its_own_that_fits_a_line() {
        for (at, flag) in FLAGS.iter().enumerate() {
            let plain = |letter: char| letter.is_ascii_lowercase() || letter == '-';
            assert!(flag.name.chars().all(plain), "{}", flag.name);
            assert!(!flag.title.is_empty() && !flag.about.is_empty());
            assert!(FLAGS[..at].iter().all(|other| other.name != flag.name));
        }
    }

    #[test]
    fn the_page_of_flags_has_one_address() {
        assert!(is_address("cambrian://flags"));
        assert!(is_address(" Cambrian://Flags/ "));
        assert!(!is_address("cambrian://flags/more"));
        assert!(!is_address("https://cambrian/flags"));
        assert!(is_own("cambrian://anything"));
        assert!(is_own("CAMBRIAN:flags"));
        assert!(!is_own("https://example.org/cambrian:"));
    }

    #[test]
    fn the_command_line_switches_a_flag_for_a_run() {
        assert_eq!(asked("see-through-bar"), Some((SEE_THROUGH_BAR, true)));
        assert_eq!(asked("see-through-bar=on"), Some((SEE_THROUGH_BAR, true)));
        assert_eq!(asked("see-through-bar=off"), Some((SEE_THROUGH_BAR, false)));
        assert_eq!(asked("see-through-bar=perhaps"), None);
        assert_eq!(asked("no-such-flag"), None);
    }
}
