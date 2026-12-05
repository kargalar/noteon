use eframe::egui::{Color32, Rgba, Ui};
use std::{collections::HashMap, sync::LazyLock};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    Programs,
    Apps,
    Social,
    Games,
    Brands,
    Symbols,
}

impl Group {
    pub(super) const ALL: [Self; 6] = [
        Self::Programs,
        Self::Apps,
        Self::Social,
        Self::Games,
        Self::Brands,
        Self::Symbols,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Programs => "Programlar",
            Self::Apps => "Uygulamalar",
            Self::Social => "Sosyal medya",
            Self::Games => "Oyunlar",
            Self::Brands => "Markalar",
            Self::Symbols => "Semboller",
        }
    }
}

pub(super) struct OtherIcon {
    pub(super) value: &'static str,
    pub(super) name: &'static str,
    pub(super) glyph: &'static str,
    pub(super) group: Group,
    color: Option<u32>,
}

impl OtherIcon {
    pub(super) fn matches(&self, query: &str) -> bool {
        let name = self.name.to_lowercase();
        let group = self.group.label().to_lowercase();
        let alias = match self.value {
            "other:x" => "twitter",
            "other:counterstrike" => "cs2 csgo counter strike",
            "other:leagueoflegends" => "lol",
            "other:playstation5" => "ps5",
            "other:claude" => "anthropic ai yapay zeka",
            _ => "",
        };
        query.split_whitespace().all(|part| {
            name.contains(part)
                || self.value.contains(part)
                || self.glyph.contains(part)
                || group.contains(part)
                || alias.contains(part)
        })
    }
}

macro_rules! brand {
    ($slug:literal, $name:literal, $group:ident, $glyph:literal, $color:literal) => {
        OtherIcon {
            value: concat!("other:", $slug),
            name: $name,
            glyph: $glyph,
            group: Group::$group,
            color: Some($color),
        }
    };
}

macro_rules! symbol {
    ($slug:literal, $name:literal, $glyph:literal) => {
        OtherIcon {
            value: concat!("other:", $slug),
            name: $name,
            glyph: $glyph,
            group: Group::Symbols,
            color: None,
        }
    };
}

const BRANDS: &[OtherIcon] = include!("other_icons/brands.rs");
const SYMBOLS: &[OtherIcon] = &[
    symbol!("atom", "Atom · Atom symbol", "⚛️"),
    symbol!("yin-yang", "Yin Yang · Denge", "☯️"),
    symbol!("peace", "Barış · Peace", "☮️"),
    symbol!("dharma-wheel", "Dharma çarkı · Dharma wheel", "☸️"),
    symbol!("radioactive", "Radyoaktif · Radioactive", "☢️"),
    symbol!("biohazard", "Biyolojik tehlike · Biohazard", "☣️"),
    symbol!("fleur-de-lis", "Zambak · Fleur-de-lis", "⚜️"),
    symbol!("trident", "Üç dişli mızrak · Trident", "🔱"),
    symbol!("om", "Om", "🕉️"),
    symbol!("star-of-david", "Davut yıldızı · Star of David", "✡️"),
    symbol!("menorah", "Menora · Menorah", "🕎"),
    symbol!("recycling", "Geri dönüşüm · Recycling", "♻️"),
    symbol!("medical", "Tıp sembolü · Medical symbol", "⚕️"),
    symbol!("infinity", "Sonsuzluk · Infinity", "♾️"),
    symbol!("nazar", "Nazar boncuğu · Nazar amulet", "🧿"),
    symbol!("hamsa", "Hamsa · Fatma Ana eli", "🪬"),
    symbol!("dna", "DNA · Genetik", "🧬"),
    symbol!("joystick", "Oyun kolu · Joystick", "🕹️"),
    symbol!("chess-pawn", "Satranç piyonu · Chess pawn", "♟️"),
    symbol!("joker", "Joker · Oyun kartı", "🃏"),
    symbol!("hanafuda", "Hanafuda · Çiçek kartı", "🎴"),
    symbol!("mahjong", "Mahjong", "🀄"),
    symbol!("slot-machine", "Slot makinesi · Slot machine", "🎰"),
    symbol!("military-medal", "Onur madalyası · Military medal", "🎖️"),
    symbol!("gold-medal", "Altın madalya · Gold medal", "🥇"),
    symbol!("silver-medal", "Gümüş madalya · Silver medal", "🥈"),
    symbol!("bronze-medal", "Bronz madalya · Bronze medal", "🥉"),
    symbol!("sports-medal", "Spor madalyası · Sports medal", "🏅"),
    symbol!("magic-wand", "Sihirli değnek · Magic wand", "🪄"),
    symbol!("musical-score", "Nota anahtarı · Musical score", "🎼"),
    symbol!("shoshinsha", "Başlangıç işareti · Shoshinsha", "🔰"),
];

pub(super) fn all() -> impl Iterator<Item = &'static OtherIcon> {
    BRANDS.iter().chain(SYMBOLS)
}

fn find(value: &str) -> Option<&'static OtherIcon> {
    static BY_VALUE: LazyLock<HashMap<&'static str, &'static OtherIcon>> =
        LazyLock::new(|| all().map(|icon| (icon.value, icon)).collect());
    if value.starts_with("other:") {
        BY_VALUE.get(value).copied()
    } else {
        None
    }
}

pub(crate) fn text(value: &str) -> &str {
    if value.starts_with("other:") {
        find(value).map_or("▤", |icon| icon.glyph)
    } else {
        value
    }
}

pub(super) fn emoji(value: &str) -> Option<&str> {
    if value.starts_with("other:") {
        let icon = find(value)?;
        icon.color.is_none().then_some(icon.glyph)
    } else {
        Some(value)
    }
}

pub(super) fn color(ui: &Ui, value: &str) -> Option<Color32> {
    let rgb = find(value)?.color?;
    let color = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    let luminance = Rgba::from(color).intensity();
    if ui.visuals().dark_mode && luminance < 0.18 {
        Some(color.lerp_to_gamma(Color32::WHITE, 0.46))
    } else if !ui.visuals().dark_mode && luminance > 0.55 {
        Some(color.lerp_to_gamma(Color32::BLACK, 0.36))
    } else {
        Some(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_has_distinct_offline_icons_in_every_group() {
        let values: HashSet<_> = all().map(|icon| icon.value).collect();
        let glyphs: HashSet<_> = all().map(|icon| icon.glyph).collect();
        assert!(values.len() >= 221 * 5);
        assert_eq!(values.len(), all().count());
        assert_eq!(glyphs.len(), all().count());
        assert!(
            Group::ALL
                .iter()
                .all(|group| all().any(|icon| icon.group == *group))
        );

        let context = eframe::egui::Context::default();
        crate::ui::theme::configure(&context);
        let _ = context.run(Default::default(), |context| {
            context.fonts(|fonts| {
                for icon in BRANDS {
                    assert!(
                        fonts.has_glyphs(&eframe::egui::FontId::default(), text(icon.value)),
                        "{} is missing from the bundled font",
                        icon.name
                    );
                }
            });
        });
        for icon in SYMBOLS {
            assert!(
                crate::ui::emoji_image_source(icon.value).is_some(),
                "{}",
                icon.name
            );
        }
    }

    #[test]
    fn other_tab_filters_by_category_and_selects_an_icon_on_desktop_and_mobile() {
        use eframe::egui::{
            self, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
        };

        fn label_pos(output: &FullOutput, label: &str) -> Pos2 {
            fn find_text(shape: &Shape, label: &str) -> Option<Pos2> {
                match shape {
                    Shape::Text(text) if text.galley.text() == label => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    Shape::Vec(shapes) => shapes.iter().find_map(|shape| find_text(shape, label)),
                    _ => None,
                }
            }
            output
                .shapes
                .iter()
                .find_map(|shape| find_text(&shape.shape, label))
                .unwrap_or_else(|| panic!("Icon picker label was not rendered: {label}"))
        }

        for mobile in [false, true] {
            let context = egui::Context::default();
            crate::ui::mobile::set_mobile_mode(&context, mobile);
            crate::ui::theme::configure(&context);
            let mut selected = String::new();
            let mut frame = |events| {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390.0, 750.0))),
                    events,
                    ..Default::default()
                };
                context.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let next = if selected.is_empty() {
                            crate::ui::add_icon_picker_button(ui, 1, crate::ui::Palette::new(true))
                                .0
                        } else {
                            crate::ui::icon_picker_button(ui, 1, &selected, 24.0, None)
                        };
                        if let Some(next) = next {
                            selected = next;
                        }
                    });
                })
            };
            let mut output = frame(Vec::new());
            for label in ["☺  İkon ekle", "Other", "Sosyal medya", "İkon ara…"] {
                let pos = label_pos(&output, label);
                frame(vec![Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    frame(vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }]);
                }
                output = frame(Vec::new());
            }
            let output = frame(vec![Event::Text("Twitter".into())]);
            let pos = label_pos(&output, text("other:x"));
            frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            label_pos(&frame(Vec::new()), text("other:x"));
            assert_eq!(selected, "other:x");
        }
    }
}
