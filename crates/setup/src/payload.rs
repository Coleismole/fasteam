//! The files that this setup brings along. A build without them can only uninstall and recover.

use std::borrow::Cow;

use crate::hook;
use crate::journal::Version;
use crate::list::FILES;
use crate::sha::{sha256, Hash};

/// Name, content and hash. Written by `build.rs`.
static BUILT_IN: &[(&str, &[u8], Hash)] = include!(concat!(env!("OUT_DIR"), "/payload.in"));

pub struct Payload {
    pub version: Version,
    /// In the order of `FILES`.
    pub files: Vec<(&'static str, Cow<'static, [u8]>, Hash)>,
}

impl Payload {
    pub fn load() -> Option<Payload> {
        if let Some(folder) = hook::var("PAYLOAD") {
            return Self::from_test(&folder);
        }
        let files = BUILT_IN.iter().map(|(n, b, h)| (*n, Cow::Borrowed(*b), *h));
        let payload = Payload {
            version: Version::parse(env!("CARGO_PKG_VERSION"))?,
            files: files.collect(),
        };
        (!payload.files.is_empty()).then_some(payload)
    }

    fn from_test(folder: &str) -> Option<Payload> {
        let files = FILES.into_iter().map(|name| {
            let bytes = std::fs::read(std::path::Path::new(folder).join(name)).ok()?;
            let hash = sha256(&bytes).ok()?;
            Some((name, Cow::Owned(bytes), hash))
        });
        Some(Payload {
            version: Version::parse(&hook::var("VERSION")?)?,
            files: files.collect::<Option<_>>()?,
        })
    }

    pub fn size(&self) -> u64 {
        self.files
            .iter()
            .map(|(_, bytes, _)| bytes.len() as u64)
            .sum()
    }
}
