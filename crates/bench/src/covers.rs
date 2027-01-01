//! Fills the picture folder of a mock before it starts, so that its window loads covers without
//! any network. All of them are one picture of our own.

use std::fs;
use std::path::{Path, PathBuf};

use hushwisp_core::{mock_app, mock_app_id};
use hushwisp_ipc::{cover_key, Kind};

const PICTURE: &[u8] = include_bytes!("../assets/cover.jpg");

/// Removes the pictures at the end, also after a failed run. Drop it after the host.
pub struct Covers {
    folder: PathBuf,
    /// Rows that the window shows with its first settings.
    pub rows: u32,
}

impl Drop for Covers {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
        // The folder of the mock, if the mock wrote nothing there itself.
        let _ = self.folder.parent().map(fs::remove_dir);
    }
}

impl Covers {
    /// For a mock with `apps` apps. The window looks for the pictures in `folder`.
    pub fn create(folder: PathBuf, apps: u32) -> Result<Covers, String> {
        fs::create_dir_all(&folder).map_err(|e| format!("cannot make the cover folder: {e}"))?;
        let mut covers = Covers { folder, rows: 0 };
        let mut keys = Vec::new();
        for n in 0..apps {
            mock_app(mock_app_id(n), &mut |row| {
                let shown = matches!(row.kind, Kind::Game | Kind::Application);
                covers.rows += u32::from(shown);
                if !row.art.is_empty() {
                    keys.push(cover_key(row.id, row.art, row.art_time));
                }
            });
        }
        let mut source = None;
        for key in keys {
            let file = covers.folder.join(format!("{key}.jpg"));
            put(&mut source, file).map_err(|e| format!("cannot write a cover: {e}"))?;
        }
        Ok(covers)
    }
}

/// A link to the last full copy, or a new copy: NTFS allows 1,023 links to one file.
fn put(source: &mut Option<PathBuf>, file: PathBuf) -> std::io::Result<()> {
    let linked = |from: &Path| fs::hard_link(from, &file).is_ok();
    if !source.as_deref().is_some_and(linked) {
        fs::write(&file, PICTURE)?;
        *source = Some(file);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_expected_cover_is_there() {
        let mock = std::env::temp_dir().join(format!("hushwisp-covers-{}", std::process::id()));
        let folder = mock.join("covers");
        let covers = Covers::create(folder.clone(), 2000).unwrap();
        // More games than the window can keep in memory, and more covers than links to one file.
        assert!((1000..2000).contains(&covers.rows));
        let mut expected = 0;
        for n in 0..2000 {
            mock_app(mock_app_id(n), &mut |row| {
                if !row.art.is_empty() {
                    let key = cover_key(row.id, row.art, row.art_time);
                    let file = fs::read(folder.join(format!("{key}.jpg"))).unwrap();
                    assert!(file == PICTURE);
                    expected += 1;
                }
            });
        }
        assert!(expected > 1023);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), expected);
        drop(covers);
        assert!(!mock.exists());

        // Whatever the mock left is kept.
        let covers = Covers::create(folder.clone(), 2).unwrap();
        fs::write(mock.join("log"), "x").unwrap();
        drop(covers);
        assert!(!folder.exists() && mock.join("log").exists());
        fs::remove_dir_all(&mock).unwrap();
    }
}
