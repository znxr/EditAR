mod avatar;
mod button;
mod checkbox;
mod chip;
mod clipped;
mod context_menu;
mod count_badge;
mod divider;
mod edge_fade;
mod empty_state;
mod icon;
mod icon_button;
mod kbd;
mod key_binding_text;
mod label;
mod list_item;
mod progress_bar;
mod resize_handle;
mod scrollbar;
mod section_header;
mod segmented_control;
mod select;
mod spinner;
mod switch;
mod tab;
mod tag;
mod text_input;
mod tooltip;

pub use avatar::Avatar;
pub use button::{Button, ButtonSize, ButtonStyle};
pub use checkbox::Checkbox;
pub use chip::Chip;
pub use clipped::Clipped;
pub use context_menu::{
    CloseSubmenu, ContextMenu, ContextMenuBuilder, ContextMenuExt, ContextMenuItem, OpenSubmenu,
    deploy_context_menu,
};
pub use count_badge::CountBadge;
pub use divider::Divider;
pub use edge_fade::{EdgeFade, Faded};
pub use empty_state::EmptyState;
pub use icon::{Icon, IconName, IconSize, own_icon};
pub use icon_button::IconButton;
pub use kbd::Kbd;
pub use key_binding_text::{MAIN_KEY, action_key, is_shadowed, key_binding_text};
pub use label::{Label, LabelSize};
pub use list_item::ListItem;
pub use progress_bar::ProgressBar;
pub use resize_handle::{DraggedResize, ResizeHandle};
pub use scrollbar::{Scrollbar, Sideways, WithBar};
pub use section_header::SectionHeader;
pub use segmented_control::SegmentedControl;
pub use select::{Select, SelectOption};
pub use spinner::Spinner;
pub use switch::Switch;
pub use tab::Tab;
pub use tag::Tag;
pub use text_input::{TextInput, TextInputEvent, input_actions};
pub use tooltip::Tooltip;

pub(crate) const DISABLED_OPACITY: f32 = 0.45;

pub(crate) type ClickHandler =
    std::rc::Rc<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static>;
