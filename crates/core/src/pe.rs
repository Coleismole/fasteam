//! Read-only inspection of the loaded steamclient64.dll image.
//!
//! The wrapper classes inside the DLL (`IClientUserMap`, ...) each load their own method name as a
//! string. Looking slots up by that name means that a Steam update that inserts methods moves us to
//! the new slot or makes us refuse. A method that keeps its name but changes its parameters is not
//! detected. MSVC RTTI tells us the class of an object before we call anything on it.

use crate::Refusal;
use std::collections::HashMap;
use std::ffi::c_void;

pub(crate) struct Image {
    base: usize,
    end: usize,
    /// Start and end of `.text`.
    text: (usize, usize),
    build: (u32, u32),
}

/// # Safety
/// `a` must be the address of readable memory for a `T`, and any bit pattern must be a valid `T`.
unsafe fn read<T: Copy>(a: usize) -> T {
    std::ptr::read_unaligned(a as *const T)
}

impl Image {
    /// # Safety
    /// `module` must be the base of an image that the loader mapped, and it must stay mapped.
    pub unsafe fn new(module: *const c_void) -> Result<Self, Refusal> {
        const HEADERS: usize = 0x1000; // the loader maps at least this page
        const AMD64: u16 = 0x8664;
        const PE32_PLUS: u16 = 0x20B;

        let base = module as usize;
        let pe_offset = read::<u32>(base + 0x3C) as usize;
        if read::<[u8; 2]>(base) != *b"MZ" || pe_offset > HEADERS - 0x108 {
            return Err(Refusal::NotX64);
        }
        let pe = base + pe_offset;
        let optional = pe + 24;
        if read::<[u8; 4]>(pe) != *b"PE\0\0"
            || read::<u16>(pe + 4) != AMD64
            || read::<u16>(optional) != PE32_PLUS
        {
            return Err(Refusal::NotX64);
        }
        let size = read::<u32>(optional + 56);
        let mut image = Self {
            base,
            end: base + size as usize,
            text: (0, 0),
            build: (read(pe + 8), size),
        };
        let sections = optional + read::<u16>(pe + 20) as usize;
        for i in 0..read::<u16>(pe + 6) as usize {
            let section = sections + i * 40;
            if !image.contains(section, 40) {
                break;
            }
            if read::<[u8; 8]>(section) == *b".text\0\0\0" {
                let start = base + read::<u32>(section + 12) as usize;
                let len = read::<u32>(section + 8) as usize;
                if !image.contains(start, len) {
                    break;
                }
                image.text = (start, start + len);
                return Ok(image);
            }
        }
        Err(Refusal::NotX64)
    }

    /// (TimeDateStamp, SizeOfImage)
    pub fn build(&self) -> (u32, u32) {
        self.build
    }

    fn contains(&self, a: usize, len: usize) -> bool {
        a >= self.base && a.checked_add(len).is_some_and(|end| end <= self.end)
    }

    fn in_text(&self, a: usize) -> bool {
        a >= self.text.0 && a < self.text.1
    }

    /// Do the first `len` bytes of the code at `start` contain `bytes`? Never looks past `.text`.
    ///
    /// # Safety
    /// `start` must come from `methods`.
    pub unsafe fn code_contains(&self, start: usize, len: usize, bytes: &[u8]) -> bool {
        let len = len.min(self.text.1 - start);
        std::slice::from_raw_parts(start as *const u8, len)
            .windows(bytes.len())
            .any(|part| part == bytes)
    }

    /// Class name from RTTI, for an object whose vtable lies in this image.
    ///
    /// # Safety
    /// `obj` must be null or point to a readable object that starts with a pointer.
    pub unsafe fn class_name(&self, obj: *const c_void) -> Option<String> {
        if obj.is_null() {
            return None;
        }
        let vtable: usize = read(obj as usize);
        // The pointer before the first slot leads to the "complete object locator".
        if !self.contains(vtable.wrapping_sub(8), 16) {
            return None;
        }
        let locator: usize = read(vtable - 8);
        // On x64 its signature is 1, and it holds its own offset.
        if !self.contains(locator, 24)
            || read::<u32>(locator) != 1
            || self.base + read::<u32>(locator + 20) as usize != locator
        {
            return None;
        }
        let name = self.base + read::<u32>(locator + 12) as usize + 16;
        let name = self.text_at(name, 200)?;
        let name = name.strip_prefix(".?AV")?.strip_suffix("@@")?;
        Some(name.to_owned())
    }

    /// Zero-terminated printable ASCII, shorter than `max`.
    unsafe fn text_at(&self, a: usize, max: usize) -> Option<String> {
        let mut s = String::new();
        for i in 0..max {
            if !self.contains(a.wrapping_add(i), 1) {
                return None;
            }
            match read::<u8>(a + i) {
                0 => return Some(s),
                c if c.is_ascii_graphic() => s.push(c as char),
                _ => return None,
            }
        }
        None
    }

    /// A method name as the wrappers use it.
    unsafe fn identifier(&self, a: usize) -> Option<String> {
        let s = self.text_at(a, 96)?;
        let ok = s.len() >= 3 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        ok.then_some(s)
    }

    /// Number of consecutive code pointers in the object's vtable.
    ///
    /// # Safety
    /// `class_name` must have returned `Some` for `obj`.
    pub unsafe fn slot_count(&self, obj: *const c_void) -> usize {
        let vtable: usize = read(obj as usize);
        (0..)
            .map(|slot| vtable + slot * 8)
            .take_while(|&a| self.contains(a, 8) && self.in_text(read(a)))
            .count()
    }

    /// Addresses that the code in `from..to` loads with `lea r64, [rip+disp32]`.
    ///
    /// # Safety
    /// `from` must lie in `.text`.
    unsafe fn loads(&self, from: usize, to: usize) -> impl Iterator<Item = usize> + '_ {
        let end = to.min(self.text.1);
        (from..end.saturating_sub(6)).filter_map(|p| {
            // SAFETY: the 7 bytes from `p` lie in `.text`.
            let (op, disp) = unsafe { (read::<[u8; 3]>(p), read::<i32>(p + 3)) };
            let lea = (op[0] == 0x48 || op[0] == 0x4C) && op[1] == 0x8D && op[2] & 0xC7 == 5;
            lea.then(|| (p + 7).wrapping_add_signed(disp as isize))
        })
    }

    /// Does the code at `slot` load a string equal to `want`?
    ///
    /// # Safety
    /// As for `slot_count`, and `slot` must be below that count.
    pub unsafe fn slot_mentions(&self, obj: *const c_void, slot: usize, want: &str) -> bool {
        let code: usize = read(read::<usize>(obj as usize) + slot * 8);
        // The last instruction may start at 0x5FF and is 7 bytes long.
        self.loads(code, code + 0x606)
            .any(|a| self.text_at(a, want.len() + 1).as_deref() == Some(want))
    }

    /// Method name to code address. A name that occurs twice (an overload) is left out, never
    /// guessed.
    ///
    /// # Safety
    /// As for `slot_count`.
    pub unsafe fn methods(&self, obj: *const c_void) -> HashMap<String, usize> {
        let vtable: usize = read(obj as usize);
        let code: Vec<usize> = (0..self.slot_count(obj))
            .map(|slot| read(vtable + slot * 8))
            .collect();
        let mut sorted = code.clone();
        sorted.sort_unstable();

        let mut found: HashMap<String, Option<usize>> = HashMap::new();
        for &start in &code {
            // Do not read into the next method.
            let next = sorted.get(sorted.partition_point(|&x| x <= start));
            let end = next.map_or(start + 0x300, |&n| n.min(start + 0x500));
            // The first identifier that a wrapper loads is its own name.
            let name = self.loads(start, end).find_map(|a| self.identifier(a));
            if let Some(name) = name {
                found
                    .entry(name)
                    .and_modify(|a| *a = None)
                    .or_insert(Some(start));
            }
        }
        found
            .into_iter()
            .filter_map(|(name, a)| Some((name, a?)))
            .collect()
    }

    /// The methods of `obj` if it is of this class, else none.
    ///
    /// # Safety
    /// As for `class_name`.
    pub unsafe fn methods_of(&self, obj: *const c_void, class: &str) -> HashMap<String, usize> {
        if self.class_name(obj).as_deref() == Some(class) {
            self.methods(obj)
        } else {
            HashMap::new()
        }
    }
}

/// A made-up image whose methods load a name and then jump to a function of the test.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        VirtualAlloc, VirtualFree, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE,
    };

    const TEXT: usize = 0x1000;
    const DATA: usize = 0x28_0000;
    pub const SIZE: usize = 0x2C_0000;
    pub const STAMP: u32 = 0x1234_5678;
    /// Counts as tested. `STAMP` does not.
    pub const TESTED_STAMP: u32 = 0x1234_5679;
    /// More than the bytes that `slot_mentions` reads, so neighbours are not seen.
    const SPACING: usize = 0x700;

    pub struct FakeImage {
        pub base: usize,
        code: usize,
        data: usize,
    }

    #[derive(Clone, Copy)]
    pub struct Class {
        pub obj: *mut c_void,
        pub vtable: usize,
        pub locator: usize,
    }

    impl FakeImage {
        pub fn new() -> Self {
            // SAFETY: fresh memory of our own.
            let base = unsafe {
                VirtualAlloc(
                    std::ptr::null(),
                    SIZE,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                )
            } as usize;
            assert_ne!(base, 0);
            let image = Self {
                base,
                code: base + TEXT,
                data: base + DATA,
            };
            let pe = base + 0x80;
            image.put(base, b"MZ");
            image.put(base + 0x3C, &0x80u32.to_le_bytes());
            image.put(pe, b"PE\0\0");
            image.put(pe + 4, &0x8664u16.to_le_bytes());
            image.put(pe + 6, &2u16.to_le_bytes()); // sections
            image.put(pe + 8, &STAMP.to_le_bytes());
            image.put(pe + 20, &240u16.to_le_bytes()); // size of optional header
            image.put(pe + 24, &0x20Bu16.to_le_bytes());
            image.put(pe + 24 + 56, &(SIZE as u32).to_le_bytes());
            let section = |i: usize, name: &[u8], start: usize, len: usize| {
                let s = pe + 24 + 240 + i * 40;
                image.put(s, name);
                image.put(s + 8, &(len as u32).to_le_bytes());
                image.put(s + 12, &(start as u32).to_le_bytes());
            };
            section(0, b".rdata", DATA, SIZE - DATA);
            section(1, b".text", TEXT, DATA - TEXT);
            image
        }

        pub fn put(&self, a: usize, bytes: &[u8]) {
            assert!(a >= self.base && a + bytes.len() <= self.base + SIZE);
            // SAFETY: inside our own allocation.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), a as *mut u8, bytes.len()) }
        }

        pub fn set_stamp(&self, stamp: u32) {
            self.put(self.base + 0x88, &stamp.to_le_bytes());
        }

        fn add_data(&mut self, bytes: &[u8]) -> usize {
            let a = self.data;
            self.put(a, bytes);
            self.data = (a + bytes.len() + 1).next_multiple_of(8); // stays zero-terminated
            a
        }

        /// `lea rax, [name]; mov rax, target; jmp rax`
        fn add_code(&mut self, name: &str, target: usize) -> usize {
            let a = self.code;
            self.code += SPACING;
            assert!(self.code <= self.base + DATA);
            let name = self.add_data(name.as_bytes());
            let disp = (name as i64 - (a as i64 + 7)) as i32;
            let mut code = vec![0x48, 0x8D, 0x05];
            code.extend(disp.to_le_bytes());
            code.extend([0x48, 0xB8]);
            code.extend(target.to_le_bytes());
            code.extend([0xFF, 0xE0]);
            self.put(a, &code);
            a
        }

        pub fn add_class(&mut self, name: &str, methods: &[(&str, usize)]) -> Class {
            let mut descriptor = vec![0u8; 16];
            descriptor.extend(format!(".?AV{name}@@").bytes());
            let descriptor = self.add_data(&descriptor);
            let locator = self.add_data(&[0u8; 24]);
            self.put(locator, &1u32.to_le_bytes());
            self.put(
                locator + 12,
                &((descriptor - self.base) as u32).to_le_bytes(),
            );
            self.put(locator + 20, &((locator - self.base) as u32).to_le_bytes());
            let mut table = locator.to_le_bytes().to_vec();
            for (name, target) in methods {
                table.extend(self.add_code(name, *target).to_le_bytes());
            }
            table.extend([0; 8]);
            let vtable = self.add_data(&table) + 8;
            let obj = self.add_data(&vtable.to_le_bytes()) as *mut c_void;
            Class {
                obj,
                vtable,
                locator,
            }
        }

        pub fn image(&self) -> Result<Image, Refusal> {
            // SAFETY: laid out like a mapped image; the tests drop the result first.
            unsafe { Image::new(self.base as *const c_void) }
        }
    }

    impl Drop for FakeImage {
        fn drop(&mut self) {
            // SAFETY: allocated in `new`.
            unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeImage, SIZE, STAMP};
    use super::*;

    #[test]
    fn headers() {
        let fake = FakeImage::new();
        assert_eq!(fake.image().ok().unwrap().build(), (STAMP, SIZE as u32));
        let pe = fake.base + 0x80;
        // Each of these alone makes the image unusable.
        for (at, bad) in [
            (fake.base, &b"ZM"[..]),
            (fake.base + 0x3C, &[0xFF; 4]),
            (pe, b"NE\0\0"),
            (pe + 4, &[0x4C, 0x01]),          // x86
            (pe + 24, &[0x0B, 0x01]),         // PE32
            (pe + 24 + 56, &[0, 0, 0, 0]),    // no size
            (pe + 24 + 240 + 40, b".code\0"), // no .text
            (pe + 24 + 240 + 48, &[0xFF; 4]), // .text longer than the image
            (pe + 24 + 240 + 52, &[0xFF; 4]), // .text outside the image
        ] {
            let fake = FakeImage::new();
            fake.put(fake.base + (at - (pe - 0x80)), bad);
            assert_eq!(fake.image().err(), Some(Refusal::NotX64), "{bad:?}");
        }
    }

    #[test]
    fn class_names_and_slots() {
        let mut fake = FakeImage::new();
        let class = fake.add_class("IFooMap", &[("First", 1), ("Second", 2), ("x", 3)]);
        let image = fake.image().ok().unwrap();
        // SAFETY: objects of the made-up image.
        unsafe {
            assert_eq!(image.class_name(class.obj).as_deref(), Some("IFooMap"));
            assert_eq!(image.class_name(std::ptr::null()), None);
            assert_eq!(image.slot_count(class.obj), 3);
            assert!(image.slot_mentions(class.obj, 1, "Second"));
            for wrong in ["First", "Secon", "Second2"] {
                assert!(!image.slot_mentions(class.obj, 1, wrong));
            }
            let methods = image.methods(class.obj);
            assert_eq!(methods.len(), 2, "one name is too short");
            assert_eq!(methods["Second"], read::<usize>(class.vtable + 8));
        }
    }

    #[test]
    fn code_is_searched_up_to_the_limit_and_the_end_of_text() {
        let mut fake = FakeImage::new();
        let class = fake.add_class("IFooMap", &[("First", 1)]);
        let image = fake.image().ok().unwrap();
        // SAFETY: code of the made-up image.
        unsafe {
            let first: usize = read(class.vtable);
            fake.put(first + 1020, &[1, 2, 3, 4]);
            assert!(image.code_contains(first, 1024, &[1, 2, 3, 4]));
            assert!(!image.code_contains(first, 1023, &[1, 2, 3, 4]));
            assert!(!image.code_contains(first, 1024, &[1, 2, 3, 5]));
            let end = image.text.1;
            fake.put(end - 2, &[1, 2, 3, 4]);
            assert!(image.code_contains(end - 2, 1024, &[1, 2]));
            assert!(!image.code_contains(end - 2, 1024, &[1, 2, 3]));
        }
    }

    #[test]
    fn duplicate_names_are_dropped() {
        let mut fake = FakeImage::new();
        let names = [("Twice", 1), ("Once", 2), ("Twice", 3), ("Twice", 4)];
        let class = fake.add_class("IFooMap", &names);
        let image = fake.image().ok().unwrap();
        // SAFETY: object of the made-up image.
        let methods = unsafe { image.methods(class.obj) };
        assert_eq!(methods.into_keys().collect::<Vec<_>>(), ["Once"]);
    }

    #[test]
    fn pointers_outside_the_image() {
        let mut fake = FakeImage::new();
        let class = fake.add_class("IFooMap", &[("First", 1), ("Second", 2)]);
        let image = fake.image().ok().unwrap();
        let end = fake.base + SIZE;
        let obj = class.obj as usize;
        // SAFETY: objects of the made-up image; that it follows no bad pointer is the test.
        unsafe {
            // A slot that is not code.
            for bad in [0, 8, usize::MAX, end, fake.base - 1, obj] {
                fake.put(class.vtable + 8, &bad.to_le_bytes());
                assert_eq!(image.slot_count(class.obj), 1);
                assert_eq!(image.methods(class.obj).len(), 1);
            }
            // The name that the first method loads.
            let first: usize = read(class.vtable);
            for bad in [i32::MIN, i32::MAX] {
                fake.put(first + 3, &bad.to_le_bytes());
                assert!(!image.slot_mentions(class.obj, 0, "First"));
                assert!(image.methods(class.obj).is_empty());
            }
            for at in [class.vtable - 8, obj] {
                let good: usize = read(at);
                for bad in [0, 8, 9, usize::MAX, end - 8, end, fake.base - 1] {
                    fake.put(at, &bad.to_le_bytes());
                    assert_eq!(image.class_name(class.obj), None);
                }
                fake.put(at, &good.to_le_bytes());
            }
            assert!(image.class_name(class.obj).is_some());
            // The class name offset, then the locator's own offset.
            fake.put(class.locator + 12, &u32::MAX.to_le_bytes());
            assert_eq!(image.class_name(class.obj), None);
        }
    }
}
