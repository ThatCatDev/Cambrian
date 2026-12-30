//! The pictures of sites that have been visited, kept so that a list of
//! places can show them without going to each. One small file a site, in a
//! folder beside the history, and no more than [`MOST`] of them.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, RgbaImage};

/// The most sites whose pictures are kept. The one longest unchanged goes
/// first.
const MOST: usize = 400;
/// The widest and tallest a kept picture is, in pixels: twice the size it
/// is drawn at, for screens that show two pixels to the point.
const LARGEST: u32 = 64;

#[derive(Default)]
pub struct Icons {
    directory: Option<PathBuf>,
    /// What has been looked up so far, with a sum of its pixels: `None` for
    /// a site with no picture kept.
    held: HashMap<String, Option<(u64, Arc<RenderImage>)>>,
}

impl Icons {
    pub fn at(directory: PathBuf) -> Self {
        Self {
            directory: Some(directory),
            held: HashMap::new(),
        }
    }

    /// Keeps a site's picture: `width * height * 4` bytes of BGRA.
    pub fn keep(&mut self, site: &str, width: u32, height: u32, pixels: &[u8]) {
        let Some(name) = file_name(site) else {
            return;
        };
        let Some((width, height, pixels)) = shrunk(width, height, pixels) else {
            return;
        };
        let sum = sum_of(&pixels);
        if matches!(self.held.get(site), Some(Some((held, _))) if *held == sum) {
            return;
        }
        if let Some(directory) = &self.directory {
            let mut bytes = Vec::with_capacity(8 + pixels.len());
            bytes.extend_from_slice(&width.to_le_bytes());
            bytes.extend_from_slice(&height.to_le_bytes());
            bytes.extend_from_slice(&pixels);
            let file = directory.join(&name);
            let new = !file.exists();
            if std::fs::create_dir_all(directory).is_ok()
                && std::fs::write(&file, bytes).is_ok()
                && new
            {
                forget_the_oldest(directory);
            }
        }
        if let Some(image) = image_of(width, height, pixels) {
            self.held.insert(site.to_owned(), Some((sum, image)));
        }
    }

    /// The picture kept for a site, if there is one.
    pub fn of(&mut self, site: &str) -> Option<Arc<RenderImage>> {
        if let Some(held) = self.held.get(site) {
            return held.as_ref().map(|(_, image)| image.clone());
        }
        let read = || {
            let bytes = std::fs::read(self.directory.as_ref()?.join(file_name(site)?)).ok()?;
            let (size, pixels) = bytes.split_at_checked(8)?;
            let width = u32::from_le_bytes(size[..4].try_into().ok()?);
            let height = u32::from_le_bytes(size[4..].try_into().ok()?);
            // A file is not trusted to be what this wrote.
            if width == 0 || height == 0 || width > LARGEST || height > LARGEST {
                return None;
            }
            Some((sum_of(pixels), image_of(width, height, pixels.to_vec())?))
        };
        let found = read();
        self.held.insert(site.to_owned(), found.clone());
        found.map(|(_, image)| image)
    }
}

fn sum_of(pixels: &[u8]) -> u64 {
    let mut sum = DefaultHasher::new();
    pixels.hash(&mut sum);
    sum.finish()
}

fn image_of(width: u32, height: u32, pixels: Vec<u8>) -> Option<Arc<RenderImage>> {
    let pixels = RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

/// The file a site's picture is kept in: its host and port, which hold
/// nothing that could lead out of the folder. `None` for anything else.
fn file_name(site: &str) -> Option<String> {
    let plain = !site.is_empty()
        && site.len() <= 200
        && !site.starts_with('.')
        && site
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'));
    plain.then(|| site.replace(':', "_").to_ascii_lowercase())
}

/// The picture made small enough to keep, each kept pixel the mean of the
/// square of pixels it stands for. `None` when the bytes are not a picture
/// of the size given.
fn shrunk(width: u32, height: u32, pixels: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (wide, tall) = (width as usize, height as usize);
    if wide == 0 || tall == 0 || wide.checked_mul(tall)?.checked_mul(4)? != pixels.len() {
        return None;
    }
    let by = width.max(height).div_ceil(LARGEST) as usize;
    if by <= 1 {
        return Some((width, height, pixels.to_vec()));
    }
    let (new_wide, new_tall) = ((wide / by).max(1), (tall / by).max(1));
    let mut small = Vec::with_capacity(new_wide * new_tall * 4);
    for row in 0..new_tall {
        for column in 0..new_wide {
            let mut sums = [0usize; 4];
            let mut count = 0;
            for y in (row * by..(row * by + by).min(tall)).take(by) {
                for x in column * by..(column * by + by).min(wide) {
                    let at = (y * wide + x) * 4;
                    for (sum, value) in sums.iter_mut().zip(&pixels[at..at + 4]) {
                        *sum += usize::from(*value);
                    }
                    count += 1;
                }
            }
            small.extend(sums.map(|sum| (sum / count.max(1)) as u8));
        }
    }
    Some((new_wide as u32, new_tall as u32, small))
}

/// Removes the pictures longest unchanged until no more than [`MOST`] are
/// left.
fn forget_the_oldest(directory: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    if files.len() <= MOST {
        return;
    }
    files.sort();
    for (_, file) in &files[..files.len() - MOST] {
        let _ = std::fs::remove_file(file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("browser-icons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn a_kept_picture_is_there_for_the_next_run() {
        let folder = folder("kept");
        let mut icons = Icons::at(folder.clone());
        assert!(icons.of("example.org").is_none());
        icons.keep("example.org", 2, 2, &[7; 16]);
        assert!(icons.of("example.org").is_some());

        let mut later = Icons::at(folder.clone());
        let image = later.of("example.org").expect("the picture");
        assert_eq!(image.size(0), gpui::size(2.into(), 2.into()));
        assert!(later.of("other.example").is_none());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_large_picture_is_kept_small() {
        let (width, height, pixels) = shrunk(256, 128, &[200; 256 * 128 * 4]).unwrap();
        assert_eq!((width, height), (64, 32));
        assert_eq!(pixels.len(), 64 * 32 * 4);
        assert!(pixels.iter().all(|value| *value == 200));
        // Bytes that are not the picture they claim to be are refused.
        assert!(shrunk(4, 4, &[0; 10]).is_none());
        assert!(shrunk(0, 4, &[]).is_none());
    }

    #[test]
    fn only_a_sites_own_name_names_a_file() {
        assert_eq!(
            file_name("Example.org:8080").as_deref(),
            Some("example.org_8080")
        );
        assert_eq!(file_name("[::1]:8000").as_deref(), Some("[__1]_8000"));
        assert_eq!(file_name("../settings"), None);
        assert_eq!(file_name(".."), None);
        assert_eq!(file_name("a/b"), None);
        assert_eq!(file_name(""), None);
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_no_picture() {
        let folder = folder("bad");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("example.org"), [1, 2, 3]).unwrap();
        let mut huge = Vec::from(100_000u32.to_le_bytes());
        huge.extend(100_000u32.to_le_bytes());
        std::fs::write(folder.join("huge.example"), huge).unwrap();
        let mut icons = Icons::at(folder.clone());
        assert!(icons.of("example.org").is_none());
        assert!(icons.of("huge.example").is_none());
        let _ = std::fs::remove_dir_all(folder);
    }
}
