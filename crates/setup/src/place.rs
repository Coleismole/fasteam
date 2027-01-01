//! The only file that knows where something is on the PC. Every path and key that the setup uses
//! comes from a `Place`.

use std::path::{Path, PathBuf};

use hushwisp_ipc::brand;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Programs, SHGetKnownFolderPath,
};

use crate::hook;
use crate::list::{HOST, SETUP};

pub struct Place {
    /// `Some("mock-<id>")` for a mock.
    pub instance: Option<String>,
    /// Folder of the programs.
    pub programs: PathBuf,
    /// Folder of the user's data.
    pub data: PathBuf,
    start_menu: PathBuf,
    /// Where the uninstaller moves itself, in this order.
    pub away: [PathBuf; 3],
    /// Below `HKEY_CURRENT_USER`.
    pub entry_key: String,
    pub run_key: String,
    /// The environment names this folder for the data instead. The user or somebody else changed it.
    pub data_elsewhere: Option<PathBuf>,
}

impl Place {
    pub fn new(mock: Option<&str>) -> Option<Place> {
        let named = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        match mock {
            None => {
                let base = known_folder(&FOLDERID_LocalAppData)?;
                let elsewhere = match named {
                    Some(named) => (!same_folder(&named, &base)).then_some(named),
                    None => None,
                };
                let menu = known_folder(&FOLDERID_Programs)?;
                let software = r"Software\Microsoft\Windows\CurrentVersion";
                Some(Self::at(None, &base, menu, software, elsewhere))
            }
            Some(id) => {
                // The only place that a mock takes from the environment, so that a test can move it.
                let named = named.filter(|path| path.is_absolute())?;
                let instance = format!("mock-{id}");
                let pc = named.join(brand::DATA_FOLDER).join(&instance).join("pc");
                let elsewhere = hook::var("ELSEWHERE").map(PathBuf::from);
                let software = format!(r"Software\hushwisp-mock\{id}\pc");
                let menu = pc.join("Start Menu");
                Some(Self::at(Some(instance), &pc, menu, &software, elsewhere))
            }
        }
    }

    fn at(
        instance: Option<String>,
        base: &Path,
        start_menu: PathBuf,
        software: &str,
        data_elsewhere: Option<PathBuf>,
    ) -> Place {
        let programs = base.join("Programs");
        Place {
            instance,
            programs: programs.join(brand::PROGRAM_FOLDER),
            data: base.join(brand::DATA_FOLDER),
            start_menu,
            // The last one is always on the drive of the programs, even if the user moved them.
            away: [base.join("Temp"), base.to_owned(), programs],
            entry_key: format!(r"{software}\Uninstall\{}", brand::ENTRY),
            run_key: format!(r"{software}\Run"),
            data_elsewhere,
        }
    }

    /// The argument that makes hushwisp and the setup use this place, too.
    pub fn mock_arg(&self) -> Option<&str> {
        self.instance.as_deref()?.strip_prefix("mock-")
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.programs.join(name)
    }

    pub fn host(&self) -> PathBuf {
        self.file(HOST)
    }

    pub fn setup(&self) -> PathBuf {
        self.file(SETUP)
    }

    /// Files of the new version, before they are moved into place.
    pub fn new_files(&self) -> PathBuf {
        self.programs.join("new")
    }

    /// Copies of the old version.
    pub fn old_files(&self) -> PathBuf {
        self.programs.join("old")
    }

    pub fn journal(&self) -> PathBuf {
        self.programs.join("update.state")
    }

    pub fn journal_draft(&self) -> PathBuf {
        self.programs.join("update.state.new")
    }

    pub fn lock(&self) -> PathBuf {
        self.programs.join("setup.lock")
    }

    pub fn link(&self) -> PathBuf {
        self.start_menu.join(format!("{}.lnk", brand::PRODUCT))
    }

    #[cfg(test)]
    pub fn move_start_menu(&mut self, folder: &Path) {
        self.start_menu = folder.to_owned();
    }

    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }

    pub fn updates(&self) -> PathBuf {
        self.data.join("update")
    }

    /// What the host shows once after an update.
    pub fn result(&self) -> PathBuf {
        self.updates().join("result")
    }

    pub fn result_draft(&self) -> PathBuf {
        self.updates().join("result.new")
    }
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut text = std::ptr::null_mut();
    let path = unsafe {
        let ok = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut text) >= 0;
        let path = (ok && !text.is_null()).then(|| crate::wide::from_wide_ptr(text));
        CoTaskMemFree(text.cast());
        path
    };
    path.map(PathBuf::from).filter(|path| path.is_absolute())
}

/// Two spellings of one folder are common: short names, links, letter case.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every path and key that the setup can use is one of these.
    fn all(place: &Place) -> (Vec<PathBuf>, [&str; 2]) {
        let mut paths = vec![
            place.programs.clone(),
            place.data.clone(),
            place.file("x"),
            place.host(),
            place.setup(),
            place.new_files(),
            place.old_files(),
            place.journal(),
            place.journal_draft(),
            place.lock(),
            place.link(),
            place.logs(),
            place.updates(),
            place.result(),
            place.result_draft(),
        ];
        paths.extend(place.away.iter().cloned());
        (paths, [&place.entry_key, &place.run_key])
    }

    #[test]
    fn a_mock_place_has_nothing_outside() {
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let pc = base.join(r"hushwisp\mock-a1\pc");
        let place = Place::new(Some("a1")).unwrap();
        let (paths, keys) = all(&place);
        for path in paths {
            assert!(path.starts_with(&pc), "{}", path.display());
        }
        for key in keys {
            assert!(key.starts_with(r"Software\hushwisp-mock\a1\pc\"), "{key}");
        }
        assert_eq!(place.mock_arg(), Some("a1"));
    }

    #[test]
    fn the_real_place_is_the_one_of_the_spec() {
        let place = Place::new(None).unwrap();
        assert!(place.programs.ends_with(r"Programs\hushwisp"));
        assert!(place.link().ends_with("hushwisp.lnk"));
        assert_eq!(
            place.entry_key,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\hushwisp"
        );
        assert_eq!(
            place.run_key,
            r"Software\Microsoft\Windows\CurrentVersion\Run"
        );
        assert_eq!(place.mock_arg(), None);
    }

    #[test]
    fn folders_are_compared_by_what_they_are() {
        let temp = std::env::temp_dir();
        assert!(same_folder(&temp, &temp.join(".")));
        assert!(!same_folder(&temp, Path::new(r"C:\")));
        assert!(same_folder(
            Path::new(r"Q:\No\Such"),
            Path::new(r"q:\no\such")
        ));
    }
}
