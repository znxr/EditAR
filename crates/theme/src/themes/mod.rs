mod daylight;
mod midnight;
mod obsidian;

use crate::Theme;

pub(crate) use midnight::midnight;

pub(crate) fn all() -> Vec<Theme> {
    vec![midnight(), obsidian::obsidian(), daylight::daylight()]
}
