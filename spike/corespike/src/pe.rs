//! Read-only inspection of the *loaded* steamclient64.dll image.
//!
//! The IPC wrapper classes inside the DLL (IClientUserMap, IClientAppManagerMap, ...) each load
//! their own method name as a string. Resolving vtable slots by that name at runtime means that, for
//! those wrapper classes, a Steam update that inserts methods moves us to the new slot or makes us
//! refuse. A method that keeps its name but changes its parameters is NOT detected.
//! The engine object is different: most of its methods carry no name, so `core.rs` uses fixed slots
//! and checks a few named anchors around them before the first call.
//! MSVC RTTI tells us the class of an interface pointer before we call anything on it.
use std::collections::HashMap;
use std::ffi::c_void;

pub struct Image {
    base: usize,
    text: (usize, usize),
    end: usize,
}

unsafe fn rd<T: Copy>(a: usize) -> T {
    std::ptr::read_unaligned(a as *const T)
}

impl Image {
    /// # Safety
    /// `module` must be the base of a loaded x64 PE image that stays loaded.
    pub unsafe fn new(module: *mut c_void) -> Result<Self, String> {
        let base = module as usize;
        let pe = base + rd::<u32>(base + 0x3C) as usize;
        if rd::<u32>(pe) != 0x4550 || rd::<u16>(pe + 24) != 0x20B {
            return Err("not an x64 PE image".into());
        }
        let nsec = rd::<u16>(pe + 6) as usize;
        let sec = pe + 24 + rd::<u16>(pe + 20) as usize;
        let size = rd::<u32>(pe + 24 + 56) as usize;
        for i in 0..nsec {
            let s = sec + i * 40;
            if rd::<[u8; 8]>(s) == *b".text\0\0\0" {
                let va = base + rd::<u32>(s + 12) as usize;
                return Ok(Self { base, text: (va, va + rd::<u32>(s + 8) as usize), end: base + size });
            }
        }
        Err("no .text section".into())
    }

    fn in_text(&self, a: usize) -> bool {
        a >= self.text.0 && a < self.text.1
    }

    fn in_image(&self, a: usize, len: usize) -> bool {
        a >= self.base && a.checked_add(len).is_some_and(|e| e <= self.end)
    }

    unsafe fn ident(&self, a: usize) -> Option<String> {
        let mut s = String::new();
        for i in 0..96 {
            if !self.in_image(a + i, 1) {
                return None;
            }
            match rd::<u8>(a + i) {
                0 => return (s.len() >= 3).then_some(s),
                c if c.is_ascii_alphanumeric() || c == b'_' => s.push(c as char),
                _ => return None,
            }
        }
        None
    }

    /// Class name from RTTI for an object whose vtable lives in this image.
    ///
    /// # Safety
    /// `obj` must be null or point to a readable object that starts with a vtable pointer.
    pub unsafe fn class_name(&self, obj: *const c_void) -> Option<String> {
        if obj.is_null() {
            return None;
        }
        let vt: usize = rd(obj as usize);
        if !self.in_image(vt.wrapping_sub(8), 16) {
            return None;
        }
        let col: usize = rd(vt - 8);
        if !self.in_image(col, 24) || rd::<u32>(col) != 1 || self.base + rd::<u32>(col + 20) as usize != col {
            return None;
        }
        let name = self.base + rd::<u32>(col + 12) as usize + 16;
        let mut s = String::new();
        for i in 0..200 {
            if !self.in_image(name + i, 1) {
                return None;
            }
            match rd::<u8>(name + i) {
                0 => break,
                c => s.push(c as char),
            }
        }
        Some(s.strip_prefix(".?AV")?.strip_suffix("@@")?.to_string())
    }

    /// Does the code at vtable slot `slot` load a string equal to `want`?
    ///
    /// # Safety
    /// As for [`Image::slot_count`]; `slot` must be below that count.
    pub unsafe fn slot_mentions(&self, obj: *const c_void, slot: usize, want: &str) -> bool {
        let f: usize = rd(rd::<usize>(obj as usize) + slot * 8);
        (f..(f + 0x600).min(self.text.1.saturating_sub(7))).any(|p| {
            let b: [u8; 3] = rd(p);
            if (b[0] != 0x48 && b[0] != 0x4C) || b[1] != 0x8D || b[2] & 0xC7 != 5 {
                return false;
            }
            let t = (p as i64 + 7 + rd::<i32>(p + 3) as i64) as usize;
            self.in_image(t, want.len() + 1) && want.bytes().chain(Some(0)).enumerate().all(|(i, c)| rd::<u8>(t + i) == c)
        })
    }

    /// Number of consecutive code pointers in the object's vtable.
    ///
    /// # Safety
    /// As for [`Image::class_name`]; call only after it returned `Some`.
    pub unsafe fn slot_count(&self, obj: *const c_void) -> usize {
        let vt: usize = rd(obj as usize);
        let mut n = 0;
        while self.in_image(vt + n * 8, 8) && self.in_text(rd(vt + n * 8)) {
            n += 1;
        }
        n
    }

    /// Map method name -> vtable slot. Ambiguous names (C++ overloads) are dropped, never guessed.
    ///
    /// # Safety
    /// As for [`Image::slot_count`].
    pub unsafe fn method_slots(&self, obj: *const c_void) -> (HashMap<String, usize>, usize) {
        let vt: usize = rd(obj as usize);
        let n = self.slot_count(obj);
        let fns: Vec<usize> = (0..n).map(|i| rd(vt + i * 8)).collect();
        let mut sorted = fns.clone();
        sorted.sort_unstable();
        let mut map: HashMap<String, Option<usize>> = HashMap::new();
        for (slot, &f) in fns.iter().enumerate() {
            let next = sorted.iter().copied().find(|&x| x > f).unwrap_or(f + 0x300);
            let end = next.min(f + 0x500).min(self.text.1);
            let mut p = f;
            while p + 7 <= end {
                let b: [u8; 3] = rd(p);
                // lea r64, [rip+disp32]
                if (b[0] == 0x48 || b[0] == 0x4C) && b[1] == 0x8D && b[2] & 0xC7 == 5 {
                    let t = (p as i64 + 7 + rd::<i32>(p + 3) as i64) as usize;
                    if self.in_image(t, 4) {
                        if let Some(name) = self.ident(t) {
                            map.entry(name).and_modify(|e| *e = None).or_insert(Some(slot));
                            break; // the first identifier a wrapper loads is its own name
                        }
                    }
                }
                p += 1;
            }
        }
        let map: HashMap<String, usize> = map.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect();
        (map, n)
    }
}
