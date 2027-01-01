use std::fmt::Write;

mod sealed {
    pub trait Sealed {}
}

/// A value that is safe to log. No other crate can add an implementation.
///
/// Text, paths, errors and bare integers do not compile. Bare integers are left out because
/// a SteamID or app id is one too; the wrapper types say what a number means.
/// ```compile_fail,E0277
/// let text = String::from("runtime");
/// hushwisp_log::log!(Info, "test.value", v = text.as_str());
/// ```
/// ```compile_fail,E0597
/// let text = String::from("runtime");
/// hushwisp_log::log!(Info, "test.value", v = hushwisp_log::Code(text.as_str()));
/// ```
/// ```compile_fail,E0277
/// hushwisp_log::log!(Info, "test.value", v = String::from("runtime"));
/// ```
/// ```compile_fail,E0277
/// hushwisp_log::log!(Info, "test.value", v = 7u32);
/// ```
/// ```compile_fail,E0277
/// hushwisp_log::log!(Info, "test.value", v = 7u64);
/// ```
/// ```compile_fail,E0277
/// hushwisp_log::log!(Info, "test.value", v = std::path::Path::new("folder"));
/// ```
/// ```compile_fail,E0277
/// hushwisp_log::log!(Info, "test.value", v = std::io::Error::last_os_error());
/// ```
pub trait LogValue: sealed::Sealed {
    #[doc(hidden)]
    fn write_to(&self, out: &mut String);
}

/// Number of things.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count(pub u32);
/// Duration in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ms(pub u32);
/// Win32 error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Os(pub u32);
/// Steam result code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EResult(pub i32);
/// Process id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pid(pub u32);
/// Version of hushwisp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version(pub [u16; 3]);
/// Fixed text from the source code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Code(pub &'static str);

/// Source file of a panic, written as its base name. The full path of a dependency contains
/// the Windows user name of whoever built it.
pub(crate) struct SourceFile<'a>(pub &'a str);

macro_rules! numbers {
    ($($name:ident),+) => {$(
        impl sealed::Sealed for $name {}
        impl LogValue for $name {
            fn write_to(&self, out: &mut String) {
                // Writing to a String cannot fail.
                let _ = write!(out, "{}", self.0);
            }
        }
    )+};
}
numbers!(Count, Ms, Os, EResult, Pid);

impl sealed::Sealed for Version {}
impl LogValue for Version {
    fn write_to(&self, out: &mut String) {
        let [a, b, c] = self.0;
        let _ = write!(out, "{a}.{b}.{c}");
    }
}

impl sealed::Sealed for bool {}
impl LogValue for bool {
    fn write_to(&self, out: &mut String) {
        out.push_str(if *self { "true" } else { "false" });
    }
}

impl sealed::Sealed for Code {}
impl LogValue for Code {
    fn write_to(&self, out: &mut String) {
        push_token(out, self.0);
    }
}

impl sealed::Sealed for SourceFile<'_> {}
impl LogValue for SourceFile<'_> {
    fn write_to(&self, out: &mut String) {
        push_token(out, self.0.rsplit(['/', '\\']).next().unwrap_or_default());
    }
}

/// A space or line break inside a value would make the line ambiguous.
fn push_token(out: &mut String, text: &str) {
    out.extend(
        text.chars()
            .map(|c| if c.is_ascii_graphic() { c } else { '_' }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &dyn LogValue) -> String {
        let mut out = String::new();
        value.write_to(&mut out);
        out
    }

    #[test]
    fn values() {
        assert_eq!(text(&Count(0)), "0");
        assert_eq!(text(&Ms(u32::MAX)), "4294967295");
        assert_eq!(text(&Os(5)), "5");
        assert_eq!(text(&EResult(-3)), "-3");
        assert_eq!(text(&Pid(1234)), "1234");
        assert_eq!(text(&true), "true");
        assert_eq!(text(&false), "false");
        assert_eq!(text(&Code("stock-steam")), "stock-steam");
        assert_eq!(text(&Code("two words\n")), "two_words_");
    }

    #[test]
    fn source_files_lose_their_folder() {
        assert_eq!(text(&SourceFile(r"C:\some\folder\src\lib.rs")), "lib.rs");
        assert_eq!(text(&SourceFile("/some/folder\\src/main.rs")), "main.rs");
        assert_eq!(text(&SourceFile("lib.rs")), "lib.rs");
        assert_eq!(text(&SourceFile("")), "");
    }
}
