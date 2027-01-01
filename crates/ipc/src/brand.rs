//! Names that end up on the PCs of users. They are fixed at the first public release; changing one
//! later needs a migration.

pub const PRODUCT: &str = "hushwisp";
pub const PUBLISHER: &str = "Coleismole";
/// Windows puts all windows with this id behind one taskbar button.
pub const APP_ID: &str = "Coleismole.Hushwisp";
/// Folder of the programs, below `%LOCALAPPDATA%\Programs`.
pub const PROGRAM_FOLDER: &str = "hushwisp";
/// Folder of the data, below `%LOCALAPPDATA%`.
pub const DATA_FOLDER: &str = "hushwisp";
/// Name of the registry entry in "Installed apps" and of the value for "start with Windows".
pub const ENTRY: &str = "hushwisp";
pub const PROJECT: &str = "https://github.com/Coleismole/hushwisp";
pub const RELEASES: &str = "https://github.com/Coleismole/hushwisp/releases/";
