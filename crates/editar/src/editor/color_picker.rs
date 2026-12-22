use gpui::{
    Bounds, DispatchPhase, EventEmitter, HitboxBehavior, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Rgba, Subscription, canvas, fill, hsla, linear_color_stop, linear_gradient,
    point, rgb, size,
};
use ui::prelude::*;

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Square,
    Hue,
}

pub struct ColorPicker {
    hue: f32,
    saturation: f32,
    value: f32,
    held: Option<Part>,
    hex: Entity<TextInput>,
    _subscription: Subscription,
}

impl EventEmitter<u32> for ColorPicker {}

pub fn to_hex(color: u32) -> String {
    format!("#{color:06x}")
}

pub fn from_hex(text: &str) -> Option<u32> {
    let text = text.trim().trim_start_matches('#').trim_start_matches("0x");
    if !text.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match text.len() {
        3 => u32::from_str_radix(&text.chars().flat_map(|c| [c, c]).collect::<String>(), 16).ok(),
        6 => u32::from_str_radix(text, 16).ok(),
        8 => u32::from_str_radix(&text[..6], 16).ok(),
        _ => None,
    }
}

pub fn channels(color: u32) -> (u8, u8, u8) {
    ((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

fn to_hsv(color: u32) -> (f32, f32, f32) {
    let (r, g, b) = channels(color);
    let (r, g, b) = (r as f32 / 255., g as f32 / 255., b as f32 / 255.);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let spread = most - least;
    let hue = if spread == 0. {
        0.
    } else if most == r {
        ((g - b) / spread).rem_euclid(6.)
    } else if most == g {
        (b - r) / spread + 2.
    } else {
        (r - g) / spread + 4.
    };
    (hue / 6., if most == 0. { 0. } else { spread / most }, most)
}

fn from_hsv(hue: f32, saturation: f32, value: f32) -> u32 {
    let part = |n: f32| {
        let k = (n + hue * 6.).rem_euclid(6.);
        let channel = value - value * saturation * k.min(4. - k).clamp(0., 1.);
        (channel * 255.).round() as u32
    };
    part(5.) << 16 | part(3.) << 8 | part(1.)
}

impl ColorPicker {
    pub fn new(color: u32, cx: &mut Context<Self>) -> Self {
        let hex = cx.new(|cx| TextInput::new(cx).with_text(to_hex(color)).compact());
        let subscription = cx.subscribe(&hex, |this, input, event, cx| {
            let typed = from_hex(input.read(cx).text()).filter(|_| {
                *event == TextInputEvent::Changed
                    && input.read(cx).text().trim_start_matches('#').len() >= 6
            });
            if let Some(color) = typed.filter(|color| *color != this.color()) {
                (this.hue, this.saturation, this.value) = to_hsv(color);
                cx.emit(color);
                cx.notify();
            }
        });
        let (hue, saturation, value) = to_hsv(color);
        Self {
            hue,
            saturation,
            value,
            held: None,
            hex,
            _subscription: subscription,
        }
    }

    pub fn color(&self) -> u32 {
        from_hsv(self.hue, self.saturation, self.value)
    }

    pub fn set(&mut self, color: u32, cx: &mut Context<Self>) {
        if color != self.color() {
            (self.hue, self.saturation, self.value) = to_hsv(color);
        }
        self.hex
            .update(cx, |hex, cx| hex.set_text(to_hex(color), cx));
        cx.notify();
    }

    fn drag(
        &mut self,
        part: Part,
        bounds: Bounds<Pixels>,
        position: gpui::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let x = ((position.x - bounds.left()) / bounds.size.width).clamp(0., 1.);
        let y = ((position.y - bounds.top()) / bounds.size.height).clamp(0., 1.);
        match part {
            Part::Square => (self.saturation, self.value) = (x, 1. - y),
            Part::Hue => self.hue = x.min(0.9999),
        }
        let color = self.color();
        self.hex
            .update(cx, |hex, cx| hex.set_text(to_hex(color), cx));
        cx.emit(color);
        cx.notify();
    }

    fn area(&self, part: Part, cx: &mut Context<Self>) -> Div {
        let picker = cx.entity();
        let (hue, saturation, value, held) = (
            self.hue,
            self.saturation,
            self.value,
            self.held == Some(part),
        );
        let shown = self.color();
        let drawn = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let white: Hsla = rgb(0xffffff).into();
                let knob = match part {
                    Part::Square => {
                        let full = hsla(hue, 1., 0.5, 1.);
                        window.paint_quad(
                            fill(
                                bounds,
                                linear_gradient(
                                    90.,
                                    linear_color_stop(white, 0.),
                                    linear_color_stop(full, 1.),
                                ),
                            )
                            .corner_radii(px(6.)),
                        );
                        let black = hsla(0., 0., 0., 1.);
                        window.paint_quad(
                            fill(
                                bounds,
                                linear_gradient(
                                    180.,
                                    linear_color_stop(black.opacity(0.), 0.),
                                    linear_color_stop(black, 1.),
                                ),
                            )
                            .corner_radii(px(6.)),
                        );
                        (
                            point(
                                bounds.left() + bounds.size.width * saturation,
                                bounds.top() + bounds.size.height * (1. - value),
                            ),
                            rgb(shown),
                        )
                    }
                    Part::Hue => {
                        let width = bounds.size.width / 6.;
                        for step in 0..6 {
                            let color = |at: usize| hsla(at as f32 / 6., 1., 0.5, 1.);
                            let area = Bounds::new(
                                point(bounds.left() + width * step as f32, bounds.top()),
                                size(width + px(0.5), bounds.size.height),
                            );
                            window.paint_quad(fill(
                                area,
                                linear_gradient(
                                    90.,
                                    linear_color_stop(color(step), 0.),
                                    linear_color_stop(color(step + 1), 1.),
                                ),
                            ));
                        }
                        (
                            point(bounds.left() + bounds.size.width * hue, bounds.center().y),
                            Rgba::from(hsla(hue, 1., 0.5, 1.)),
                        )
                    }
                };
                let side = px(14.);
                let place = Bounds::new(knob.0 - point(side / 2., side / 2.), size(side, side));
                window.paint_quad(
                    fill(place, knob.1)
                        .corner_radii(side / 2.)
                        .border_widths(px(2.))
                        .border_color(white),
                );
                let view = picker.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                        view.update(cx, |this, cx| {
                            this.held = Some(part);
                            this.drag(part, bounds, event.position, cx);
                        });
                    }
                });
                if held {
                    let view = picker.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            view.update(cx, |this, cx| this.drag(part, bounds, event.position, cx));
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                        picker.update(cx, |this, cx| {
                            this.held = None;
                            cx.notify();
                        });
                    });
                }
            },
        );
        div().size_full().child(drawn.size_full())
    }
}

impl Render for ColorPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        v_flex()
            .w(rems_from_px(240.))
            .gap_2p5()
            .child(
                div()
                    .w_full()
                    .h(rems_from_px(150.))
                    .child(self.area(Part::Square, cx)),
            )
            .child(
                div()
                    .w_full()
                    .h(rems_from_px(12.))
                    .child(self.area(Part::Hue, cx)),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .size(rems_from_px(26.))
                            .rounded_md()
                            .border_1()
                            .border_color(colors.border)
                            .bg(rgb(self.color())),
                    )
                    .child(div().flex_1().min_w_0().child(self.hex.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for color in [0x000000, 0xffffff, 0x8f72ff, 0xff0000, 0x12ab34, 0x010203] {
            let (h, s, v) = to_hsv(color);
            assert_eq!(from_hsv(h, s, v), color, "{color:06x}");
        }
        assert_eq!(from_hex("#abc"), Some(0xaabbcc));
        assert_eq!(from_hex("zz"), None);
    }
}
