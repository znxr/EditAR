use gpui::{App, Img, Styled, img};
use theme::{ActiveTheme, Appearance};

use crate::rems_from_px;

pub const LOGO_SIZES: [u32; 3] = [22, 60, 72];

pub const DEV: bool = option_env!("EDITAR_DEV").is_some();
pub const NAME: &str = if DEV { "EditAR-Dev" } else { "EditAR" };

pub fn logo(size: u32, cx: &App) -> Img {
    debug_assert!(LOGO_SIZES.contains(&size), "no logo drawn for {size} px");
    let kind = match cx.theme().appearance {
        _ if DEV => "dev/",
        Appearance::Dark => "",
        Appearance::Light => "light/",
    };
    img(format!("images/logo/{kind}{size}.png")).size(rems_from_px(size as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_logo_size_has_its_images() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        for size in LOGO_SIZES {
            for kind in ["", "light/", "dev/"] {
                let path = root.join(format!("images/logo/{kind}{size}.png"));
                let bytes =
                    std::fs::read(&path).unwrap_or_else(|_| panic!("missing {}", path.display()));
                let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
                assert_eq!(width, size * 2, "{} is not drawn at 2x", path.display());
            }
        }
    }
}
