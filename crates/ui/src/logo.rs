use gpui::{App, Img, Styled, img};
use theme::{ActiveTheme, Appearance};

use crate::rems_from_px;

pub const LOGO_SIZES: [u32; 3] = [22, 60, 72];

pub fn logo(size: u32, cx: &App) -> Img {
    debug_assert!(LOGO_SIZES.contains(&size), "no logo drawn for {size} px");
    img(logo_path(size, cx.theme().appearance)).size(rems_from_px(size as f32))
}

fn logo_path(size: u32, appearance: Appearance) -> String {
    match appearance {
        Appearance::Dark => format!("images/logo/{size}.png"),
        Appearance::Light => format!("images/logo/light/{size}.png"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_logo_size_has_a_dark_and_a_light_image() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        for size in LOGO_SIZES {
            for appearance in [Appearance::Dark, Appearance::Light] {
                let path = root.join(logo_path(size, appearance));
                let bytes =
                    std::fs::read(&path).unwrap_or_else(|_| panic!("missing {}", path.display()));
                let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
                assert_eq!(width, size * 2, "{} is not drawn at 2x", path.display());
            }
        }
    }
}
