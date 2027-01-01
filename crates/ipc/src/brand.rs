//! Names that end up on the PCs of users. They are fixed at the first public release; changing one
//! later needs a migration.

pub const PRODUCT: &str = "fasteam";
pub const PUBLISHER: &str = "Coleismole";
/// Windows puts all windows with this id behind one taskbar button.
pub const APP_ID: &str = "Coleismole.Fasteam";
/// Folder of the programs, below `%LOCALAPPDATA%\Programs`.
pub const PROGRAM_FOLDER: &str = "fasteam";
/// Folder of the data, below `%LOCALAPPDATA%`.
pub const DATA_FOLDER: &str = "fasteam";
/// Name of the registry entry in "Installed apps" and of the value for "start with Windows".
pub const ENTRY: &str = "fasteam";
pub const PROJECT: &str = "https://github.com/Coleismole/fasteam";
pub const RELEASES: &str = "https://github.com/Coleismole/fasteam/releases/";
