use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const BG: Color32 = Color32::from_rgb(17, 18, 22);
pub const PANEL: Color32 = Color32::from_rgb(26, 28, 34);
pub const RAISED: Color32 = Color32::from_rgb(40, 43, 52);
pub const LINE: Color32 = Color32::from_rgb(52, 56, 67);
pub const TEXT: Color32 = Color32::from_rgb(214, 218, 226);
pub const DIM: Color32 = Color32::from_rgb(142, 149, 163);
pub const ACCENT: Color32 = Color32::from_rgb(255, 170, 51);
pub const PLAYHEAD: Color32 = Color32::from_rgb(255, 82, 82);
pub const ERROR: Color32 = Color32::from_rgb(255, 120, 110);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.extreme_bg_color = BG;
        v.faint_bg_color = RAISED;
        v.selection.bg_fill = Color32::from_rgb(122, 78, 16);
        v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(255, 226, 180));
        v.hyperlink_color = ACCENT;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.bg_fill = RAISED;
        v.widgets.inactive.weak_bg_fill = RAISED;
        v.widgets.hovered.bg_fill = Color32::from_rgb(56, 60, 72);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(56, 60, 72);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(4);
        }
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(7.0, 3.0);
    });
}

/// Bigger targets for fingers.
pub fn density(ctx: &egui::Context, touch: bool) {
    ctx.all_styles_mut(|s| {
        let k = if touch { 1.0 } else { 0.0 };
        s.spacing.button_padding = egui::vec2(7.0 + 2.0 * k, 3.0 + 4.0 * k);
        s.spacing.interact_size.y = 18.0 + 12.0 * k;
        s.spacing.icon_width = 14.0 + 6.0 * k;
    });
}

/// egui's own fonts, plus the few icons they lack.
fn base() -> egui::FontDefinitions {
    let mut f = egui::FontDefinitions::default();
    let icons = egui::FontData::from_static(include_bytes!("../../assets/fonts/Symbols.ttf"));
    f.font_data.insert("icons".into(), std::sync::Arc::new(icons));
    f.families.values_mut().for_each(|l| l.push("icons".into()));
    f
}

#[cfg(target_arch = "wasm32")]
pub fn fonts(ctx: &egui::Context) {
    ctx.set_fonts(base());
}

/// The Windows interface font, with its symbol font for icons.
#[cfg(not(target_arch = "wasm32"))]
pub fn fonts(ctx: &egui::Context) {
    let dir = std::env::var_os("WINDIR").map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from).join("Fonts");
    let mut f = base();
    for (name, file, first) in [("ui", "segoeui.ttf", true), ("symbols", "seguisym.ttf", false)] {
        let Ok(b) = std::fs::read(dir.join(file)) else { continue };
        f.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(b)));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            let list = f.families.entry(fam.clone()).or_default();
            if first && fam == egui::FontFamily::Proportional {
                list.insert(0, name.into());
            } else {
                list.push(name.into());
            }
        }
    }
    ctx.set_fonts(f);
}

#[cfg(test)]
mod tests {
    /// Outside Windows only the bundled fonts exist, and they must have every
    /// icon the interface draws.
    #[test]
    fn bundled_fonts_cover_the_icons() {
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(super::base());
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        let src = concat!(include_str!("mod.rs"), include_str!("viewer.rs"), include_str!("inspector.rs"), include_str!("library.rs"), include_str!("timeline.rs"));
        let icons: std::collections::BTreeSet<char> = src.chars().filter(|c| !c.is_ascii()).collect();
        assert!(icons.contains(&'▶'));
        let id = eframe::egui::FontId::proportional(14.0);
        let gone: Vec<char> = icons.into_iter().filter(|c| !ctx.fonts_mut(|f| f.has_glyph(&id, *c))).collect();
        assert!(gone.is_empty(), "no glyph for {gone:?}");
    }
}
