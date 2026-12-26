use eframe::egui;

const CHOICES: [(&str, &str, &[u8]); 3] = [
    (
        "inter",
        "Inter",
        include_bytes!("../assets/fonts/Inter.ttf"),
    ),
    (
        "plex",
        "IBM Plex Sans",
        include_bytes!("../assets/fonts/IBMPlexSans.ttf"),
    ),
    (
        "jetbrains",
        "JetBrains Mono",
        include_bytes!("../assets/fonts/JetBrainsMono.ttf"),
    ),
];

const EMOJI_FONT: &[u8] = include_bytes!("../assets/fonts/NotoEmoji.ttf");

fn system_emoji_font() -> Option<Vec<u8>> {
    let candidates: &[&str] = if cfg!(windows) {
        &[r"C:\Windows\Fonts\seguiemj.ttf"]
    } else if cfg!(target_os = "linux") {
        &[
            "/usr/share/fonts/truetype/noto/NotoEmoji-Regular.ttf",
            "/usr/share/fonts/google-noto-emoji/NotoEmoji-Regular.ttf",
            "/usr/share/fonts/noto/NotoEmoji-Regular.ttf",
        ]
    } else {
        &[]
    };
    candidates.iter().find_map(|path| std::fs::read(path).ok())
}

pub fn apply(ctx: &egui::Context, choice: &str) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "noto_emoji_full".into(),
        egui::FontData::from_static(EMOJI_FONT).tweak(egui::FontTweak {
            scale: 0.95,
            ..Default::default()
        }),
    );
    let system_emoji = system_emoji_font().map(|bytes| {
        fonts.font_data.insert(
            "system_emoji_fallback".into(),
            egui::FontData::from_owned(bytes),
        );
        "system_emoji_fallback"
    });
    if let Some(&(id, _, bytes)) = CHOICES.iter().find(|(id, _, _)| *id == choice) {
        fonts
            .font_data
            .insert(id.into(), egui::FontData::from_static(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, id.into());
    }
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let fallbacks = fonts.families.entry(family).or_default();
        let position = fallbacks
            .iter()
            .position(|name| name == "NotoEmoji-Regular" || name == "emoji-icon-font")
            .unwrap_or(fallbacks.len());
        if !fallbacks.iter().any(|name| name == "noto_emoji_full") {
            fallbacks.insert(position, "noto_emoji_full".into());
        }
        if let Some(name) = system_emoji {
            if !fallbacks.iter().any(|existing| existing == name) {
                let position = fallbacks
                    .iter()
                    .position(|existing| {
                        existing == "NotoEmoji-Regular" || existing == "emoji-icon-font"
                    })
                    .unwrap_or(fallbacks.len());
                fallbacks.insert(position, name.into());
            }
        }
    }
    ctx.set_fonts(fonts);
}

pub fn picker(ui: &mut egui::Ui, choice: &mut String) {
    ui.label("Шрифт интерфейса");
    let name = CHOICES
        .iter()
        .find(|(id, _, _)| *id == choice)
        .map_or("Стандартный", |(_, name, _)| *name);
    egui::ComboBox::from_id_salt("interface_font")
        .selected_text(name)
        .show_ui(ui, |ui| {
            ui.selectable_value(choice, String::new(), "Стандартный");
            for (id, name, _) in CHOICES {
                ui.selectable_value(choice, id.into(), name);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_choice_round_trips_and_renders_cyrillic() {
        let mut config: crate::config::Config = toml::from_str("").unwrap();
        assert!(config.interface_font.is_empty());
        for (id, _, _) in CHOICES {
            config.interface_font = id.into();
            let saved = toml::to_string(&config).unwrap();
            let loaded: crate::config::Config = toml::from_str(&saved).unwrap();
            assert_eq!(loaded.interface_font, id);
            let ctx = egui::Context::default();
            apply(&ctx, id);
            let _ = ctx.run(Default::default(), |ctx| {
                assert!(ctx
                    .fonts(|fonts| fonts
                        .has_glyphs(&egui::FontId::proportional(16.0), "Шрифт Ёж 500%")));
            });
        }
    }

    #[test]
    fn bundled_emoji_font_covers_common_and_new_emoji_for_every_interface_font() {
        let samples = "😀 😂 🥹 😍 😎 🤔 👀 👍 🫶 🎉 🔥 💜 ❤️ ✨ 🎤 🎧 🔊 🫠 🫡 🫣 🫥 🩷 🪿 🪼 🫩 🪾 🫆 🫜";
        for choice in ["", "inter", "plex", "jetbrains"] {
            let ctx = egui::Context::default();
            apply(&ctx, choice);
            let _ = ctx.run(Default::default(), |ctx| {
                let missing = ctx.fonts(|fonts| {
                    let font = egui::FontId::proportional(18.0);
                    samples
                        .chars()
                        .filter(|character| *character != ' ')
                        .filter(|character| !fonts.has_glyphs(&font, &character.to_string()))
                        .collect::<Vec<_>>()
                });
                assert!(
                    missing.is_empty(),
                    "emoji fallback failed for interface font {choice:?}: {missing:?}"
                );
            });
        }
    }
}
