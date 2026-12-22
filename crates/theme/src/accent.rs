use gpui::Hsla;

use crate::{Appearance, hex};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Accent {
    #[default]
    Violet,
    Indigo,
    Teal,
    Emerald,
    Amber,
    Rose,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AccentPalette {
    pub(crate) base: Hsla,
    pub(crate) hover: Hsla,
    pub(crate) text: Hsla,
}

impl AccentPalette {
    fn new(base: u32, hover: u32, text: u32) -> Self {
        Self {
            base: hex(base),
            hover: hex(hover),
            text: hex(text),
        }
    }
}

impl Accent {
    pub const ALL: [Accent; 6] = [
        Accent::Violet,
        Accent::Indigo,
        Accent::Teal,
        Accent::Emerald,
        Accent::Amber,
        Accent::Rose,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Accent::Violet => "Violet",
            Accent::Indigo => "Indigo",
            Accent::Teal => "Teal",
            Accent::Emerald => "Emerald",
            Accent::Amber => "Amber",
            Accent::Rose => "Rose",
        }
    }

    pub fn swatch(self, appearance: Appearance) -> Hsla {
        self.palette(appearance).base
    }

    pub(crate) fn palette(self, appearance: Appearance) -> AccentPalette {
        match appearance {
            Appearance::Dark => self.dark_palette(),
            Appearance::Light => self.light_palette(),
        }
    }

    fn dark_palette(self) -> AccentPalette {
        match self {
            Accent::Violet => AccentPalette::new(0x8f72ff, 0xa48cff, 0xbcabff),
            Accent::Indigo => AccentPalette::new(0x7c8cff, 0x95a2ff, 0xa9b4ff),
            Accent::Teal => AccentPalette::new(0x2ec4b6, 0x4dd6c9, 0x7ae3d8),
            Accent::Emerald => AccentPalette::new(0x34d399, 0x56e0ad, 0x7eeac0),
            Accent::Amber => AccentPalette::new(0xf5a524, 0xffb84a, 0xffc970),
            Accent::Rose => AccentPalette::new(0xfb7185, 0xfd8b9c, 0xfda4b2),
        }
    }

    fn light_palette(self) -> AccentPalette {
        match self {
            Accent::Violet => AccentPalette::new(0x6a4cf0, 0x5a3bdc, 0x5b3fd6),
            Accent::Indigo => AccentPalette::new(0x4558e0, 0x3646c8, 0x3a4ccc),
            Accent::Teal => AccentPalette::new(0x0d7d76, 0x0a6a64, 0x0b6f69),
            Accent::Emerald => AccentPalette::new(0x0b7a53, 0x086645, 0x0a6c4a),
            Accent::Amber => AccentPalette::new(0xb45309, 0x984507, 0xa04a08),
            Accent::Rose => AccentPalette::new(0xd4245a, 0xb81d4d, 0xbd2052),
        }
    }
}
