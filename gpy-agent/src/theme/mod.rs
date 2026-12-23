//! Theme loading, prompt values, and hot-reload behind an `Arc<RwLock<Arc<ThemeState>>>`.

pub mod export;
pub mod load;
mod locate;
pub mod manager;
pub mod model;
pub mod overlay;
mod parse;
mod poll;
mod released_hashes;
pub mod retire;
mod sha256;
mod source_watch;
pub mod user_copy;
pub mod warnings;

pub(crate) use locate::BUILTIN_TABLES;
pub use manager::ThemeManager;
pub use model::{
    CharacterTheme, ClockTheme, DirectoryTheme, DurationTheme, GitState, GitTextElement, GitTheme,
    PluginSegmentTheme, RecommendedDirectory, RecommendedUi, SegmentThemes, StatusTheme,
    ThemeConfig, UiTheme, normalise, normalised_table,
};
pub use overlay::{ChainLink, LoadedTheme, ThemeChain};
pub use parse::{FromTableError, RequiredTable, from_table, parse, parse_table};
