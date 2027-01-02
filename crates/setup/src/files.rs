//! Writing, moving and deleting. Nothing here follows a link in the last part of a path, and only
//! `remove_tree` deletes something whose name it does not know.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::mem::{size_of, zeroed};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
    GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, EqualSid, GetAce, WinAuthenticatedUserSid, WinBuiltinGuestsSid,
    WinBuiltinUsersSid, WinWorldSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, FileDispositionInfoEx, GetDiskFreeSpaceExW, MoveFileExW,
    SetFileAttributesW, SetFileInformationByHandle, DELETE, FILE_APPEND_DATA,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_DELETE_CHILD, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;

use crate::hook;
use crate::sha::{sha256, Hash};
use crate::wide::wide;

/// Longer than the 15 s that a second start of hushwisp waits.
const LOCKED_LIMIT: Duration = Duration::from_secs(20);

/// Two names in one folder that stand for one text: it is written to the first, then renamed.
pub fn write_text(draft: &Path, path: &Path, text: &str) -> io::Result<()> {
    remove(draft)?;
    write_new(draft, text.as_bytes())?;
    replace(draft, path)
}

pub fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Writes a new file and reads it back.
pub fn write_checked(path: &Path, bytes: &[u8], hash: &Hash) -> io::Result<()> {
    write_new(path, bytes)?;
    if self::hash(path)? != Some(*hash) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

/// `None` if there is no such file. Anything but a normal file is an error.
pub fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    when_unlocked(|| read_now(path))
}

fn read_now(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path);
    let mut file = match file {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if is_link(&file)? {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

pub fn hash(path: &Path) -> io::Result<Option<Hash>> {
    read(path)?.map(|bytes| sha256(&bytes)).transpose()
}

fn is_link(file: &File) -> io::Result<bool> {
    Ok(file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// Moves a file over another one. If that one is still in use, it tries again for a while.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    allow_replacing(to);
    let (from, to) = (wide(from), wide(to));
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    patiently(|| {
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })
}

/// Windows does not replace a read-only file. If this fails, the move says why.
fn allow_replacing(path: &Path) {
    let Ok(attributes) = fs::symlink_metadata(path).map(|m| m.file_attributes()) else {
        return;
    };
    let other = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
    if attributes & FILE_ATTRIBUTE_READONLY != 0 && attributes & other == 0 {
        unsafe { SetFileAttributesW(wide(path).as_ptr(), attributes & !FILE_ATTRIBUTE_READONLY) };
    }
}

/// Moves a file to a new name on the same drive. That also works for a program that runs.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    if unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// When waiting for a locked file ends that is met from now on.
pub fn time_limit() -> Instant {
    Instant::now() + hook::limit("LOCK_MS", LOCKED_LIMIT)
}

fn patiently<T>(work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry(time_limit(), in_use, work)
}

/// For reading and starting: a scanner may have a new file to itself for a moment. "Access denied"
/// is an answer here and not worth waiting for.
pub fn when_unlocked<T>(work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let locked = |e: &io::Error| {
        let codes = [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION];
        e.raw_os_error()
            .is_some_and(|code| codes.contains(&(code as u32)))
    };
    retry(time_limit(), locked, work)
}

fn retry<T>(
    end: Instant,
    again: impl Fn(&io::Error) -> bool,
    mut work: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    loop {
        match work() {
            Err(e) if again(&e) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

fn in_use(e: &io::Error) -> bool {
    let codes = [
        ERROR_ACCESS_DENIED, // for a program that runs
        ERROR_SHARING_VIOLATION,
        ERROR_LOCK_VIOLATION,
        ERROR_USER_MAPPED_FILE,
    ];
    e.raw_os_error()
        .is_some_and(|code| codes.contains(&(code as u32)))
}

/// An entry that was opened to be deleted. Its name cannot be given to something else meanwhile.
struct Doomed(File);

impl Doomed {
    fn open(path: &Path) -> io::Result<Option<Doomed>> {
        let file = OpenOptions::new()
            .access_mode(DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path);
        match file {
            Ok(file) => Ok(Some(Doomed(file))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn is_folder(&self) -> io::Result<bool> {
        let attributes = self.0.metadata()?.file_attributes();
        Ok(attributes & FILE_ATTRIBUTE_DIRECTORY != 0
            && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }

    /// A folder must be empty.
    fn delete(self) -> io::Result<()> {
        let handle = self.0.as_raw_handle();
        // The first way also works for a read-only file, and the name is free at once.
        let ex = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        if set_information(handle, FileDispositionInfoEx, &ex).is_ok() {
            return Ok(());
        }
        let plain = FILE_DISPOSITION_INFO { DeleteFile: true };
        set_information(handle, FileDispositionInfo, &plain)
    }
}

fn set_information<T>(handle: HANDLE, class: i32, info: &T) -> io::Result<()> {
    let size = size_of::<T>() as u32;
    let info = std::ptr::from_ref(info).cast();
    if unsafe { SetFileInformationByHandle(handle, class, info, size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Deletes a file or a link itself, if it is there. A folder is an error.
pub fn remove(path: &Path) -> io::Result<()> {
    patiently(|| remove_now(path))
}

/// The same without waiting for somebody who still uses it.
pub fn remove_now(path: &Path) -> io::Result<()> {
    match Doomed::open(path)? {
        Some(entry) if entry.is_folder()? => Err(ErrorKind::IsADirectory.into()),
        Some(entry) => entry.delete(),
        None => Ok(()),
    }
}

/// Deletes a folder if it is empty. A link in its place stays.
pub fn remove_empty(path: &Path) -> io::Result<()> {
    match Doomed::open(path)? {
        Some(entry) if entry.is_folder()? => entry.delete(),
        Some(_) => Err(ErrorKind::NotADirectory.into()),
        None => Ok(()),
    }
}

/// Deletes a folder with everything in it. Links in it are deleted themselves and never entered. It
/// waits for locked files until `end`, and one that stays locked does not save the others.
pub fn remove_tree(path: &Path, end: Instant) -> io::Result<()> {
    let Some(entry) = retry(end, in_use, || Doomed::open(path))? else {
        return Ok(());
    };
    if entry.is_folder()? {
        remove_children(&entry, path, None, end)?;
    }
    entry.delete()
}

/// The same for what is in a folder, except `keep`. The folder stays.
pub fn empty_tree(path: &Path, keep: Option<&str>, end: Instant) -> io::Result<()> {
    match retry(end, in_use, || Doomed::open(path))? {
        Some(entry) if entry.is_folder()? => remove_children(&entry, path, keep, end),
        Some(_) => Err(ErrorKind::NotADirectory.into()),
        None => Ok(()),
    }
}

/// While the folder is open nobody can put something else in its place.
fn remove_children(
    _open: &Doomed,
    path: &Path,
    keep: Option<&str>,
    end: Instant,
) -> io::Result<()> {
    let mut result = Ok(());
    for child in fs::read_dir(path)? {
        let child = child?;
        if keep.is_none_or(|keep| child.file_name() != keep) {
            result = result.and(remove_tree(&child.path(), end));
        }
    }
    result
}

/// Deletes the files in a folder whose names are known, then the folder if nothing else is in it.
/// A link in the place of the folder stays. A locked file does not save the others.
pub fn remove_known(folder: &Path, known: impl Fn(&str) -> bool) -> io::Result<()> {
    match is_folder(folder)? {
        None => return Ok(()),
        Some(false) => return Err(ErrorKind::NotADirectory.into()),
        Some(true) => {}
    }
    let end = time_limit();
    let mut result = Ok(());
    for name in names(folder)? {
        if known(&name) {
            result = result.and(retry(end, in_use, || remove_now(&folder.join(&name))));
        }
    }
    result.and_then(|()| remove_empty(folder))
}

/// Names that are not plain text are left out. The folder is not empty then.
pub fn names(folder: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.extend(entry?.file_name().into_string().ok());
    }
    Ok(names)
}

/// `None`: nothing is there. `Some(false)`: a file or a link.
pub fn is_folder(path: &Path) -> io::Result<Option<bool>> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            let link = m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
            Ok(Some(m.is_dir() && !link))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether none of these is a link or a file. Then nothing that is written into them lands elsewhere.
pub fn no_links(folders: &[&Path]) -> bool {
    folders
        .iter()
        .all(|folder| matches!(is_folder(folder), Ok(None | Some(true))))
}

/// Bytes that this user can still write in the folder.
pub fn free_space(folder: &Path) -> io::Result<u64> {
    if let Some(bytes) = hook::var("FREE").and_then(|text| text.parse().ok()) {
        return Ok(bytes);
    }
    let mut free = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide(folder).as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}

/// Held by the one setup that works in a folder. A file and not a mutex, because a mutex belongs to
/// one session and the folder to all sessions of the user.
pub struct Lock(#[allow(dead_code)] File);

impl Lock {
    /// `None`: another setup holds it.
    pub fn take(path: &Path) -> io::Result<Option<Lock>> {
        let start = Instant::now();
        loop {
            let file = OpenOptions::new()
                .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path);
            let code = match file {
                Ok(file) => return Ok(Some(Lock(file))),
                Err(e) => e,
            };
            match code.raw_os_error().map(|code| code as u32) {
                Some(ERROR_SHARING_VIOLATION) => return Ok(None),
                // The last holder is just closing it.
                Some(ERROR_ACCESS_DENIED) if start.elapsed() < Duration::from_secs(1) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => return Err(code),
            }
        }
    }
}

/// Whether a group that holds other users of this PC may write into the folder. They could swap a
/// program there. If Windows does not tell, the answer is yes.
pub fn others_may_write(folder: &Path) -> bool {
    const WRITE: u32 = GENERIC_WRITE
        | windows_sys::Win32::Foundation::GENERIC_ALL
        | FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD
        | DELETE
        | WRITE_DAC
        | WRITE_OWNER;
    let groups = [
        WinWorldSid,
        WinBuiltinUsersSid,
        WinAuthenticatedUserSid,
        WinBuiltinGuestsSid,
    ];
    let groups = groups.map(|kind| unsafe {
        // 68 bytes is the longest possible SID. u32, because it must be aligned.
        let mut sid = [0u32; 17];
        let mut size = 68;
        let ok = CreateWellKnownSid(
            kind,
            std::ptr::null_mut(),
            sid.as_mut_ptr().cast(),
            &mut size,
        );
        (ok != 0).then_some(sid)
    });
    unsafe {
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = zeroed();
        let code = GetNamedSecurityInfoW(
            wide(folder).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        );
        if code != 0 {
            return true;
        }
        let mut open = dacl.is_null(); // no list: everybody may do everything
        for i in 0..if open { 0 } else { (*dacl).AceCount } {
            let mut ace = std::ptr::null_mut();
            if GetAce(dacl, i.into(), &mut ace) == 0 {
                open = true;
                break;
            }
            // Other kinds that allow something need special tools to make, and only the owner can.
            if u32::from((*ace.cast::<ACE_HEADER>()).AceType) != ACCESS_ALLOWED_ACE_TYPE {
                continue;
            }
            let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
            let sid = (&raw mut (*ace).SidStart).cast();
            let known = |group: &Option<[u32; 17]>| {
                group
                    .as_ref()
                    .is_none_or(|group| EqualSid(group.as_ptr().cast_mut().cast(), sid) != 0)
            };
            open |= (*ace).Mask & WRITE != 0 && groups.iter().any(known);
        }
        windows_sys::Win32::Foundation::LocalFree(descriptor);
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("hushwisp-setup-files-{}-{n}", std::process::id());
            let path = std::env::temp_dir().join(name);
            fs::create_dir(&path).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = remove_tree(&self.0, time_limit());
        }
    }

    /// A junction needs no special right, unlike a symbolic link.
    fn junction(at: &Path, to: &Path) {
        let mut line = std::ffi::OsString::from("/c mklink /J \"");
        line.push(at);
        line.push("\" \"");
        line.push(to);
        line.push("\"");
        use std::os::windows::process::CommandExt;
        let done = Command::new("cmd").raw_arg(line).output().unwrap();
        assert!(done.status.success());
    }

    #[test]
    fn deleting_never_enters_a_link() {
        let folder = Folder::new();
        let (tree, foreign) = (folder.0.join("tree"), folder.0.join("foreign"));
        fs::create_dir_all(tree.join("a/b")).unwrap();
        fs::write(tree.join("a/b/c"), "x").unwrap();
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join("keep"), "x").unwrap();
        junction(&tree.join("a/link"), &foreign);

        assert!(remove_known(&tree.join("a/link"), |_| true).is_err());
        assert!(remove_empty(&tree.join("a/link")).is_err());
        assert!(remove(&tree).is_err(), "a folder is not a file");
        assert!(remove_empty(&tree).is_err(), "not empty");
        let mut readonly = fs::metadata(tree.join("a/b/c")).unwrap().permissions();
        readonly.set_readonly(true);
        fs::set_permissions(tree.join("a/b/c"), readonly).unwrap();
        remove_tree(&tree, time_limit()).unwrap();
        assert!(!tree.exists());
        assert!(foreign.join("keep").exists());

        junction(&tree, &foreign);
        assert!(empty_tree(&tree, None, time_limit()).is_err());
        remove_tree(&tree, time_limit()).unwrap();
        assert!(!tree.exists() && foreign.join("keep").exists());
        remove_tree(&tree, time_limit()).unwrap();
        remove(&tree).unwrap();
    }

    #[test]
    fn a_locked_file_does_not_save_the_others() {
        let folder = Folder::new();
        for name in ["a", "b", "c"] {
            fs::write(folder.0.join(name), "x").unwrap();
        }
        let lock = |name: &str| {
            let mut options = OpenOptions::new();
            let options = options.read(true).share_mode(FILE_SHARE_READ);
            options.open(folder.0.join(name)).unwrap()
        };
        let held = lock("a");
        assert!(remove_tree(&folder.0, Instant::now()).is_err());
        assert_eq!(names(&folder.0).unwrap(), ["a"]);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(500));
                drop(held);
            });
            remove_tree(&folder.0, time_limit()).unwrap();
        });
        assert!(!folder.0.exists());
    }

    #[test]
    fn a_read_only_file_is_replaced() {
        let folder = Folder::new();
        let (from, to) = (folder.0.join("from"), folder.0.join("to"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        let mut readonly = fs::metadata(&to).unwrap().permissions();
        readonly.set_readonly(true);
        fs::set_permissions(&to, readonly).unwrap();
        replace(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
    }

    #[test]
    fn unknown_files_stay() {
        let folder = Folder::new();
        for name in ["a.jpg", "b.jpg", "mine.txt"] {
            fs::write(folder.0.join(name), "x").unwrap();
        }
        assert!(remove_known(&folder.0, |name| name.ends_with(".jpg")).is_err());
        assert_eq!(names(&folder.0).unwrap(), ["mine.txt"]);
        remove_known(&folder.0, |_| true).unwrap();
        assert!(!folder.0.exists());
    }

    #[test]
    fn one_lock_at_a_time() {
        let folder = Folder::new();
        let path = folder.0.join("setup.lock");
        let first = Lock::take(&path).unwrap();
        assert!(first.is_some());
        assert!(Lock::take(&path).unwrap().is_none());
        drop(first);
        assert!(!path.exists());
        // One that a power cut left behind.
        fs::write(&path, "").unwrap();
        assert!(Lock::take(&path).unwrap().is_some());
        assert!(Lock::take(&folder.0.join("no/setup.lock")).is_err());
    }

    #[test]
    fn a_folder_that_others_can_write_to_is_found() {
        let folder = Folder::new();
        assert!(!others_may_write(&folder.0));
        for (group, rights, open) in [
            ("*S-1-5-32-545", "(OI)(CI)RX", false),
            ("*S-1-5-32-545", "(OI)(CI)M", true),
            ("*S-1-1-0", "W", true),
            ("*S-1-5-11", "(OI)(CI)F", true),
            ("*S-1-5-32-546", "(WD)", true),
        ] {
            let folder = Folder::new();
            let done = Command::new("icacls")
                .arg(&folder.0)
                .args(["/grant", &format!("{group}:{rights}")])
                .output()
                .unwrap();
            assert!(done.status.success());
            assert_eq!(others_may_write(&folder.0), open, "{group} {rights}");
        }
        assert!(others_may_write(&folder.0.join("none")));
    }
}
