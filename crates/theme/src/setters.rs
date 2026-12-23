use std::sync::atomic::Ordering::Relaxed;

use gpui::{App, Pixels, SharedString, px};

use crate::{
    Accent, ActiveTheme, Density, HIGH_CONTRAST, Scheme, Theme, ThemeMeta, ThemeRegistry, Themes,
};

pub const MIN_FONT_SIZE: Pixels = px(10.);
pub const MAX_FONT_SIZE: Pixels = px(22.);

pub fn themes(cx: &App) -> Vec<ThemeMeta> {
    ThemeRegistry::global(cx).metas(active_accent(cx))
}

pub fn active_accent(cx: &App) -> Accent {
    cx.theme().accent
}

fn base(cx: &App) -> &Theme {
    &cx.global::<Themes>().base
}

fn base_mut(cx: &mut App) -> &mut Theme {
    &mut cx.global_mut::<Themes>().base
}

fn dress(name: &str, accent: Accent, glass: Option<f32>, from: &Theme, cx: &App) -> Option<Theme> {
    let mut next = ThemeRegistry::global(cx).theme(name)?.clone();
    next.fonts = from.fonts.clone();
    next.density = from.density;
    next.glass = glass;
    next.apply_accent(accent);
    if HIGH_CONTRAST.load(Relaxed) {
        next.apply_contrast();
    }
    if let Some(opacity) = glass {
        next.apply_glass(opacity);
    }
    Some(next)
}

pub fn set_theme(name: &str, cx: &mut App) {
    let current = base(cx);
    if let Some(next) = dress(name, current.accent, current.glass, current, cx) {
        *base_mut(cx) = next;
        cx.refresh_windows();
    }
}

pub fn set_others(wanted: &[(String, Accent)], cx: &mut App) {
    let from = base(cx);
    let others: Vec<_> = wanted
        .iter()
        .map(|(name, accent)| {
            dress(name, *accent, from.glass, from, cx).unwrap_or_else(|| from.clone())
        })
        .collect();
    if !others.is_empty() || !cx.global::<Themes>().others.is_empty() {
        cx.global_mut::<Themes>().others = others;
        cx.refresh_windows();
    }
}

pub fn set_custom(schemes: &[Scheme], cx: &mut App) {
    let custom = schemes.iter().map(Scheme::theme).collect();
    cx.global_mut::<ThemeRegistry>().set_custom(custom);
}

pub fn refresh_theme(name: &str, cx: &mut App) {
    let current = cx.theme();
    if let Some(next) = dress(name, current.accent, current.glass, current, cx) {
        *cx.global_mut::<Themes>().current_mut() = next;
        cx.refresh_windows();
    }
}

pub fn set_accent(accent: Accent, cx: &mut App) {
    let current = base(cx);
    if current.accent == accent {
        return;
    }
    if let Some(next) = dress(&current.name, accent, current.glass, current, cx) {
        *base_mut(cx) = next;
        cx.refresh_windows();
    }
}

pub fn set_glass(glass: Option<f32>, cx: &mut App) {
    let current = base(cx);
    if current.glass == glass {
        return;
    }
    if let Some(next) = dress(&current.name, current.accent, glass, current, cx) {
        *base_mut(cx) = next;
        cx.refresh_windows();
    }
}

pub fn set_ui_font_size(size: Pixels, cx: &mut App) {
    let size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    if base(cx).fonts.ui_size != size {
        base_mut(cx).fonts.ui_size = size;
        cx.refresh_windows();
    }
}

pub fn set_mono_font_size(size: Pixels, cx: &mut App) {
    let size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    if base(cx).fonts.mono_size != size {
        base_mut(cx).fonts.mono_size = size;
        cx.refresh_windows();
    }
}

pub fn set_mono_line_ratio(ratio: f32, cx: &mut App) {
    if base(cx).fonts.mono_line_ratio != ratio {
        base_mut(cx).fonts.mono_line_ratio = ratio;
        cx.refresh_windows();
    }
}

pub fn set_mono_font_family(family: SharedString, cx: &mut App) {
    if !family.trim().is_empty() && base(cx).fonts.mono != family {
        base_mut(cx).fonts.mono = family;
        cx.refresh_windows();
    }
}

pub fn set_density(density: Density, cx: &mut App) {
    if base(cx).density != density {
        base_mut(cx).density = density;
        density.publish();
        cx.refresh_windows();
    }
}
