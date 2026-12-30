use eframe::egui::{self, Color32};
use hexa_ui::{Palette, VIDEO};

const P: Palette = Palette::dark(&VIDEO);
pub const BG: Color32 = P.bg;
pub const PANEL: Color32 = P.panel;
pub const RAISED: Color32 = P.raised;
pub const LINE: Color32 = P.line;
pub const TEXT: Color32 = P.text;
pub const DIM: Color32 = P.dim;
pub const ACCENT: Color32 = P.accent;
/// Marks animations.
pub const MOTION: Color32 = Color32::from_rgb(120, 220, 232);
pub const PLAYHEAD: Color32 = Color32::from_rgb(255, 82, 82);
pub const ERROR: Color32 = P.error;

pub fn apply(ctx: &egui::Context) {
    hexa_ui::install(ctx, &VIDEO);
    ctx.set_theme(egui::Theme::Dark);
}

/// Bigger targets for fingers.
pub fn density(ctx: &egui::Context, touch: bool) {
    hexa_ui::touch(ctx, touch);
}

/// The given fonts, plus the few icons they lack.
fn with_icons(mut f: egui::FontDefinitions) -> egui::FontDefinitions {
    let icons = egui::FontData::from_static(include_bytes!("../../assets/fonts/Symbols.ttf"));
    f.font_data.insert("icons".into(), std::sync::Arc::new(icons));
    f.families.values_mut().for_each(|l| l.push("icons".into()));
    f
}

pub fn fonts(ctx: &egui::Context) {
    ctx.set_fonts(with_icons(hexa_ui::fonts()));
}

#[cfg(test)]
mod tests {
    /// Outside Windows only the bundled fonts exist, and they must have every
    /// icon the interface draws.
    #[test]
    fn bundled_fonts_cover_the_icons() {
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(super::with_icons(Default::default()));
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        let src = concat!(include_str!("mod.rs"), include_str!("viewer.rs"), include_str!("inspector.rs"), include_str!("library.rs"), include_str!("timeline.rs"), include_str!("paths.rs"), include_str!("keys.rs"));
        let icons: std::collections::BTreeSet<char> = src.chars().filter(|c| !c.is_ascii()).collect();
        assert!(icons.contains(&'▶'));
        let id = eframe::egui::FontId::proportional(14.0);
        let gone: Vec<char> = icons.into_iter().filter(|c| !ctx.fonts_mut(|f| f.has_glyph(&id, *c))).collect();
        assert!(gone.is_empty(), "no glyph for {gone:?}");
    }
}
