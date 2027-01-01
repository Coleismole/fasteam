//! Names that end up on the PCs of users. They are fixed at the first public release; changing one
//! later needs a migration.

pub const PRODUCT: &str = "vapour";
pub const PUBLISHER: &str = "Coleismole";
/// Windows puts all windows with this id behind one taskbar button.
pub const APP_ID: &str = "Coleismole.Vapour";
/// Folder of the programs, below `%LOCALAPPDATA%\Programs`.
pub const PROGRAM_FOLDER: &str = "vapour";
/// Folder of the data, below `%LOCALAPPDATA%`.
pub const DATA_FOLDER: &str = "vapour";
/// Name of the registry entry in "Installed apps" and of the value for "start with Windows".
pub const ENTRY: &str = "vapour";
pub const PROJECT: &str = "https://github.com/Coleismole/vapour";
pub const RELEASES: &str = "https://github.com/Coleismole/vapour/releases/";
