use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Ui, Vec2};

use super::palette::Palette;

const MOBILE_MODE_ID: &str = "noteon-mobile-mode";

pub const TOUCH_HEIGHT: f32 = 44.0;
pub const TOUCH_COMPACT: f32 = 38.0;
pub const TOP_BAR_HEIGHT: f32 = 48.0;
pub const BOTTOM_NAV_HEIGHT: f32 = 56.0;
pub const EDITOR_ACCESSORY_HEIGHT: f32 = 46.0;

pub fn is_mobile_build() -> bool {
    cfg!(target_os = "android")
        || std::env::var_os("NOTEON_MOBILE")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

pub fn is_mobile(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(MOBILE_MODE_ID)))
        .unwrap_or_else(is_mobile_build)
}

pub fn set_mobile_mode(ctx: &egui::Context, enabled: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(MOBILE_MODE_ID), enabled));
}

pub fn touch_icon_button(ui: &mut Ui, label: &str, color: Color32) -> egui::Response {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        widgets.inactive.bg_stroke = Stroke::NONE;
        ui.add(
            egui::Button::new(RichText::new(label).size(16.0).color(color))
                .frame(true)
                .min_size(Vec2::new(40.0, 40.0))
                .corner_radius(CornerRadius::same(10)),
        )
    })
    .inner
}

pub fn mobile_top_bar_frame(palette: Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.sidebar)
        .inner_margin(Margin::symmetric(8, 4))
        .stroke(Stroke::new(1.0_f32, palette.border))
}

pub fn mobile_pill_button(
    ui: &mut Ui,
    label: &str,
    selected: bool,
    palette: Palette,
) -> egui::Response {
    let fill = if selected {
        palette.accent_soft
    } else {
        palette.field
    };
    let stroke = if selected {
        Stroke::new(1.2_f32, palette.accent)
    } else {
        Stroke::new(1.0_f32, palette.border)
    };
    let text_color = if selected {
        palette.text
    } else {
        palette.muted
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(13.0).color(text_color).strong())
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(10))
            .min_size(Vec2::new(0.0, 36.0)),
    )
}
