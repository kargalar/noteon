use std::{collections::HashMap, sync::LazyLock};

use crate::config::MONOCHROME_GLYPHS;

pub(super) const PREFIX: &str = "mono:";

pub(super) fn text(value: &str) -> &str {
    static GLYPHS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
        MONOCHROME_GLYPHS
            .iter()
            .map(|&(_, value, glyph)| (value, glyph))
            .collect()
    });
    GLYPHS.get(value).copied().unwrap_or("▤")
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, FontId};
    use std::collections::HashSet;

    #[test]
    fn monochrome_catalog_has_distinct_renderable_icons() {
        let icons = crate::config::MONOCHROME_ICONS;
        let values: HashSet<_> = icons.iter().map(|&(_, value)| value).collect();
        let glyphs: HashSet<_> = MONOCHROME_GLYPHS
            .iter()
            .map(|&(_, _, glyph)| glyph)
            .collect();
        assert!(values.len() >= 58 * 5);
        assert_eq!(values.len(), icons.len());
        assert_eq!(glyphs.len(), MONOCHROME_GLYPHS.len());

        let context = Context::default();
        crate::ui::theme::configure(&context);
        let _ = context.run(Default::default(), |context| {
            context.fonts(|fonts| {
                for &(name, value, glyph) in MONOCHROME_GLYPHS {
                    assert_eq!(crate::ui::page_icon_text(value), glyph);
                    assert!(crate::ui::emoji_image_source(value).is_none());
                    assert!(fonts.has_glyphs(&FontId::default(), glyph), "{name}");
                }
            });
        });
    }
}
