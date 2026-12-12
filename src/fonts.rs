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

pub fn apply(ctx: &egui::Context, choice: &str) {
    let mut fonts = egui::FontDefinitions::default();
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
}
