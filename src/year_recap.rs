use eframe::egui::{
    self, vec2, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, RichText, Sense, Stroke,
};

use crate::config::Config;
use crate::seasonal_time::ClockSource;
use crate::year_stats::YearUsage;
use crate::{donate, pal, winter_ui};

const GOLD: Color32 = Color32::from_rgb(255, 207, 111);
const MINT: Color32 = Color32::from_rgb(112, 231, 177);
const CORAL: Color32 = Color32::from_rgb(255, 119, 111);
const SKY: Color32 = Color32::from_rgb(112, 207, 255);
const LILAC: Color32 = Color32::from_rgb(192, 145, 255);
const CREAM: Color32 = Color32::from_rgb(255, 245, 220);
const SILVER: Color32 = Color32::from_rgb(202, 215, 225);
const BRONZE: Color32 = Color32::from_rgb(218, 146, 93);

fn alpha(color: Color32, opacity: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), opacity)
}

fn hash01(mut value: f32) -> f32 {
    value = (value * 12.9898).sin() * 43758.5453;
    value - value.floor()
}

fn plural_word<'a>(count: u64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let last_two = count % 100;
    let last = count % 10;
    if (11..=14).contains(&last_two) {
        many
    } else if last == 1 {
        one
    } else if (2..=4).contains(&last) {
        few
    } else {
        many
    }
}

fn count_label(count: u64, one: &str, few: &str, many: &str) -> String {
    format!("{count} {}", plural_word(count, one, few, many))
}

fn duration_label(seconds: u64) -> String {
    if seconds == 0 {
        return "0 сек".to_owned();
    }
    if seconds < 60 {
        return format!("{seconds} сек");
    }
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let rest = seconds % 60;
    if hours > 0 {
        if minutes > 0 {
            format!("{hours} ч {minutes} мин")
        } else {
            format!("{hours} ч")
        }
    } else if rest > 0 {
        format!("{minutes} мин {rest} сек")
    } else {
        format!("{minutes} мин")
    }
}

fn elide(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut result: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    result.push('…');
    result
}

fn blend4(tl: Color32, tr: Color32, br: Color32, bl: Color32, tx: f32, ty: f32) -> Color32 {
    let top = donate::mix(tl, tr, tx);
    let bottom = donate::mix(bl, br, tx);
    donate::mix(top, bottom, ty)
}

fn gradient_quad(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    tl: Color32,
    tr: Color32,
    br: Color32,
    bl: Color32,
) {
    const STEPS: usize = 7;
    let radius = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    let corners = [
        (
            Pos2::new(rect.right() - radius, rect.top() + radius),
            -90.0_f32,
        ),
        (
            Pos2::new(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            Pos2::new(rect.left() + radius, rect.bottom() - radius),
            90.0,
        ),
        (Pos2::new(rect.left() + radius, rect.top() + radius), 180.0),
    ];
    let mut perimeter = Vec::new();
    for (center, start) in corners {
        for step in 0..=STEPS {
            let angle = (start + 90.0 * step as f32 / STEPS as f32).to_radians();
            perimeter.push(Pos2::new(
                center.x + angle.cos() * radius,
                center.y + angle.sin() * radius,
            ));
        }
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), blend4(tl, tr, br, bl, 0.5, 0.5));
    for point in &perimeter {
        let tx = ((point.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
        let ty = ((point.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        mesh.colored_vertex(*point, blend4(tl, tr, br, bl, tx, ty));
    }
    let count = perimeter.len() as u32;
    for index in 0..count {
        mesh.add_triangle(0, 1 + index, 1 + (index + 1) % count);
    }
    painter.add(mesh);
}

fn paint_sparkle(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let stroke = Stroke::new((size * 0.23).clamp(0.7, 1.4), color);
    painter.line_segment([center - vec2(size, 0.0), center + vec2(size, 0.0)], stroke);
    painter.line_segment([center - vec2(0.0, size), center + vec2(0.0, size)], stroke);
    painter.circle_filled(center, (size * 0.18).max(0.7), color);
}

#[derive(Clone)]
struct RankRow {
    name: String,
    amount: u64,
    value: String,
    detail: String,
}

struct TopVoice {
    name: String,
    processed_seconds: u64,
    activations: u64,
}

struct TopSound {
    name: String,
    playbacks: u64,
}

struct RecapData {
    sound_playbacks: u64,
    voice_seconds: u64,
    voice_activations: u64,
    voice_count: usize,
    sound_count: usize,
    top_voice: Option<TopVoice>,
    top_sound: Option<TopSound>,
    voice_rows: Vec<RankRow>,
    sound_rows: Vec<RankRow>,
}

impl RecapData {
    fn from_usage(usage: &YearUsage, cfg: &Config) -> Self {
        let mut voices: Vec<_> = usage
            .voices
            .iter()
            .filter(|voice| voice.activations > 0 || voice.processed_seconds > 0)
            .cloned()
            .collect();
        voices.sort_by(|left, right| {
            right
                .processed_seconds
                .cmp(&left.processed_seconds)
                .then_with(|| right.activations.cmp(&left.activations))
                .then_with(|| left.id.cmp(&right.id))
        });
        let mut sounds: Vec<_> = usage
            .sounds
            .iter()
            .filter(|sound| sound.playbacks > 0)
            .cloned()
            .collect();
        sounds.sort_by(|left, right| {
            right
                .playbacks
                .cmp(&left.playbacks)
                .then_with(|| left.name.cmp(&right.name))
        });

        let voice_seconds: u64 = voices.iter().map(|voice| voice.processed_seconds).sum();
        let voice_activations: u64 = voices.iter().map(|voice| voice.activations).sum();
        let sound_playbacks: u64 = sounds.iter().map(|sound| sound.playbacks).sum();
        let use_voice_time = voice_seconds > 0;

        let voice_rows = voices
            .iter()
            .take(5)
            .map(|voice| {
                let name = voice_name(cfg, &voice.id);
                if use_voice_time {
                    let share = if voice_seconds > 0 {
                        voice.processed_seconds as f32 / voice_seconds as f32 * 100.0
                    } else {
                        0.0
                    };
                    RankRow {
                        name,
                        amount: voice.processed_seconds,
                        value: duration_label(voice.processed_seconds),
                        detail: format!(
                            "{} · {:.0}% времени",
                            count_label(voice.activations, "включение", "включения", "включений"),
                            share
                        ),
                    }
                } else {
                    RankRow {
                        name,
                        amount: voice.activations,
                        value: count_label(
                            voice.activations,
                            "включение",
                            "включения",
                            "включений",
                        ),
                        detail: "голос, который включали чаще других".to_owned(),
                    }
                }
            })
            .collect();

        let sound_rows = sounds
            .iter()
            .take(5)
            .map(|sound| {
                let share = if sound_playbacks > 0 {
                    sound.playbacks as f32 / sound_playbacks as f32 * 100.0
                } else {
                    0.0
                };
                RankRow {
                    name: sound.name.clone(),
                    amount: sound.playbacks,
                    value: count_label(sound.playbacks, "запуск", "запуска", "запусков"),
                    detail: format!("{share:.0}% всех звуков года"),
                }
            })
            .collect();

        let top_voice = voices.first().map(|voice| TopVoice {
            name: voice_name(cfg, &voice.id),
            processed_seconds: voice.processed_seconds,
            activations: voice.activations,
        });
        let top_sound = sounds.first().map(|sound| TopSound {
            name: sound.name.clone(),
            playbacks: sound.playbacks,
        });

        Self {
            sound_playbacks,
            voice_seconds,
            voice_activations,
            voice_count: voices.len(),
            sound_count: sounds.len(),
            top_voice,
            top_sound,
            voice_rows,
            sound_rows,
        }
    }

    fn empty() -> Self {
        Self {
            sound_playbacks: 0,
            voice_seconds: 0,
            voice_activations: 0,
            voice_count: 0,
            sound_count: 0,
            top_voice: None,
            top_sound: None,
            voice_rows: Vec::new(),
            sound_rows: Vec::new(),
        }
    }

    fn has_any(&self) -> bool {
        self.sound_playbacks > 0 || self.voice_seconds > 0 || self.voice_activations > 0
    }
}

fn voice_name(cfg: &Config, id: &str) -> String {
    cfg.voices
        .iter()
        .find(|voice| voice.id == id)
        .map(|voice| voice.name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| id.to_owned())
}

pub fn show_unavailable(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 210.0), Sense::hover());
    let painter = ui.painter();
    let p = pal();
    gradient_quad(
        painter,
        rect,
        20.0,
        donate::mix(p.bg, MINT, 0.12),
        p.card,
        donate::mix(p.bg, CORAL, 0.10),
        p.card,
    );
    painter.rect_stroke(rect, 20.0, Stroke::new(1.0_f32, alpha(GOLD, 60)));
    winter_ui::paint_title_snowflake(painter, rect.center() - vec2(0.0, 52.0), 0.0, GOLD);
    painter.text(
        rect.center() + vec2(0.0, 2.0),
        Align2::CENTER_CENTER,
        "Итоги года ждут своего часа",
        FontId::proportional(26.0),
        CREAM,
    );
    painter.text(
        rect.center() + vec2(0.0, 44.0),
        Align2::CENTER_CENTER,
        "Экран откроется с 30 декабря по 1 января.",
        FontId::proportional(14.0),
        p.dim,
    );
}

pub fn show(
    ui: &mut egui::Ui,
    cfg: &Config,
    usage: Option<&YearUsage>,
    year: i32,
    clock_source: ClockSource,
    collection_started: Option<&str>,
) {
    let time = ui.input(|input| input.time) as f32;
    let data = usage
        .map(|usage| RecapData::from_usage(usage, cfg))
        .unwrap_or_else(RecapData::empty);

    hero(ui, year, &data, time);
    ui.add_space(14.0);
    metrics_grid(ui, &data, time);
    if !data.has_any() {
        empty_note(ui, usage.is_some());
    }
    spotlights(ui, &data, time);
    rankings(ui, &data, time);
    facts(ui, &data, time);

    let source = match clock_source {
        ClockSource::Online => "Дата сверена через интернет.",
        ClockSource::Local if cfg!(windows) => "Используется системное время Windows.",
        ClockSource::Local => "Используется системное время компьютера.",
    };
    if let Some(started) = collection_started {
        ui.label(
            RichText::new(crate::collection_message(started))
                .small()
                .color(pal().dim),
        );
    }
    ui.label(RichText::new(source).small().color(pal().dim));
}

fn hero(ui: &mut egui::Ui, year: i32, data: &RecapData, time: f32) {
    let width = ui.available_width();
    let compact = width < 760.0;
    let height = if compact { 310.0 } else { 284.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    let clip = painter.with_clip_rect(rect);

    gradient_quad(
        &clip,
        rect,
        24.0,
        Color32::from_rgb(10, 52, 43),
        Color32::from_rgb(39, 43, 72),
        Color32::from_rgb(82, 29, 48),
        Color32::from_rgb(15, 31, 31),
    );
    clip.circle_filled(
        egui::pos2(rect.left() + width * 0.12, rect.bottom() + 45.0),
        145.0,
        Color32::from_rgba_unmultiplied(40, 202, 142, 20),
    );
    clip.circle_filled(
        egui::pos2(rect.right() - 30.0, rect.top() + 5.0),
        125.0,
        Color32::from_rgba_unmultiplied(255, 120, 104, 20),
    );
    clip.rect_stroke(rect, 24.0, Stroke::new(1.1_f32, alpha(GOLD, 68)));
    clip.rect_stroke(
        rect.shrink(7.0),
        18.0,
        Stroke::new(0.8_f32, Color32::from_rgba_unmultiplied(255, 232, 178, 24)),
    );

    for index in 0..11 {
        let seed = index as f32 + 4.0;
        let point = egui::pos2(
            rect.left() + 18.0 + hash01(seed * 2.1) * (width - 36.0),
            rect.top() + 16.0 + hash01(seed * 5.7) * (height - 32.0),
        );
        if compact && point.y > rect.top() + 145.0 {
            continue;
        }
        let pulse = 0.55 + 0.45 * (time * 1.7 + seed).sin().abs();
        paint_sparkle(
            &clip,
            point,
            1.8 + hash01(seed * 8.3) * 3.2,
            Color32::from_rgba_unmultiplied(255, 223, 145, (55.0 + 100.0 * pulse) as u8),
        );
    }

    let disc_center = if compact {
        egui::pos2(rect.center().x, rect.top() + 211.0)
    } else {
        egui::pos2(rect.right() - 154.0, rect.center().y - 2.0)
    };
    let disc_radius = if compact { 56.0 } else { 102.0 };
    paint_year_disc(&clip, disc_center, disc_radius, year, time);
    winter_ui::paint_snowflake(
        &clip,
        disc_center + vec2(-disc_radius * 0.92, -disc_radius * 0.66),
        if compact { 6.0 } else { 10.5 },
        time * 0.06,
        alpha(CREAM, 130),
    );
    winter_ui::paint_snowflake(
        &clip,
        disc_center + vec2(disc_radius * 0.88, disc_radius * 0.68),
        if compact { 4.5 } else { 7.5 },
        -time * 0.05 + 0.4,
        alpha(CREAM, 100),
    );

    let badge_text = "VOICE MIXER · ИТОГИ ГОДА";
    let badge_font = FontId::proportional(10.5);
    let badge_width = badge_text.chars().count() as f32 * 7.1 + 30.0;
    let badge_rect = if compact {
        Rect::from_center_size(
            egui::pos2(rect.center().x, rect.top() + 31.0),
            vec2(badge_width, 25.0),
        )
    } else {
        Rect::from_min_size(
            egui::pos2(rect.left() + 36.0, rect.top() + 31.0),
            vec2(badge_width, 25.0),
        )
    };
    clip.rect_filled(badge_rect, 12.5, alpha(GOLD, 28));
    clip.rect_stroke(badge_rect, 12.5, Stroke::new(1.0_f32, alpha(GOLD, 100)));
    clip.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        badge_text,
        badge_font,
        CREAM,
    );

    if compact {
        clip.text(
            egui::pos2(rect.center().x, rect.top() + 55.0),
            Align2::CENTER_TOP,
            "Твой год в звуке",
            FontId::proportional(34.0),
            CREAM,
        );
        clip.text(
            egui::pos2(rect.center().x, rect.top() + 103.0),
            Align2::CENTER_CENTER,
            format!("Голоса, звуки и моменты {year} года"),
            FontId::proportional(13.5),
            Color32::from_rgba_unmultiplied(232, 240, 231, 210),
        );
    } else {
        clip.text(
            egui::pos2(rect.left() + 36.0, rect.top() + 78.0),
            Align2::LEFT_TOP,
            "Твой год в звуке",
            FontId::proportional(44.0),
            CREAM,
        );
        clip.text(
            egui::pos2(rect.left() + 38.0, rect.top() + 141.0),
            Align2::LEFT_TOP,
            format!("Голоса, звуки и моменты, которые звучали в {year}"),
            FontId::proportional(15.0),
            Color32::from_rgba_unmultiplied(232, 240, 231, 210),
        );
    }

    let summary = if data.has_any() {
        format!(
            "{} · {} в голосах",
            count_label(data.sound_playbacks, "звук", "звука", "звуков"),
            duration_label(data.voice_seconds)
        )
    } else {
        "Твоя звуковая история только начинается".to_owned()
    };
    if compact {
        clip.text(
            egui::pos2(rect.center().x, rect.bottom() - 24.0),
            Align2::CENTER_CENTER,
            elide(&summary, 44),
            FontId::proportional(11.5),
            alpha(CREAM, 185),
        );
    } else {
        clip.text(
            egui::pos2(rect.left() + 38.0, rect.bottom() - 29.0),
            Align2::LEFT_CENTER,
            summary,
            FontId::proportional(12.5),
            alpha(CREAM, 185),
        );
    }
    ui.add_space(2.0);
}

fn paint_year_disc(painter: &Painter, center: Pos2, radius: f32, year: i32, time: f32) {
    painter.circle_filled(center, radius + 22.0, alpha(GOLD, 13));
    painter.circle_filled(center, radius + 9.0, alpha(GOLD, 16));
    painter.circle_filled(
        center,
        radius,
        Color32::from_rgba_unmultiplied(8, 24, 27, 214),
    );
    painter.circle_stroke(center, radius, Stroke::new(1.5_f32, alpha(GOLD, 145)));
    painter.circle_stroke(center, radius - 8.0, Stroke::new(1.0_f32, alpha(MINT, 55)));
    painter.circle_stroke(
        center,
        radius - 20.0,
        Stroke::new(1.0_f32, alpha(CORAL, 50)),
    );

    let rotation = time * 0.035;
    for index in 0..40 {
        let angle = rotation + index as f32 * std::f32::consts::TAU / 40.0;
        let direction = vec2(angle.cos(), angle.sin());
        let long = index % 5 == 0;
        painter.line_segment(
            [
                center + direction * (radius - if long { 17.0 } else { 13.0 }),
                center + direction * (radius - 6.0),
            ],
            Stroke::new(
                if long { 1.25_f32 } else { 0.75 },
                alpha(if long { GOLD } else { CREAM }, if long { 95 } else { 38 }),
            ),
        );
    }
    painter.circle_stroke(
        center,
        radius * 0.69,
        Stroke::new(1.0_f32, alpha(CREAM, 42)),
    );
    painter.text(
        center + vec2(0.0, radius * 0.07),
        Align2::CENTER_CENTER,
        year.to_string(),
        FontId::proportional(radius * 0.64),
        GOLD,
    );
    winter_ui::paint_star(
        painter,
        center + vec2(0.0, -radius - 1.0),
        radius * 0.09,
        CREAM,
    );
}

struct MetricTile {
    label: &'static str,
    value: String,
    detail: &'static str,
    accent: Color32,
}

fn metrics_grid(ui: &mut egui::Ui, data: &RecapData, time: f32) {
    let width = ui.available_width();
    let columns = if width >= 1040.0 {
        4
    } else if width >= 560.0 {
        2
    } else {
        1
    };
    let gap = 12.0;
    let tile_width = ((width - gap * (columns - 1) as f32) / columns as f32).max(120.0);
    let tiles = [
        MetricTile {
            label: "ЗВУКОВ В ЭФИРЕ",
            value: data.sound_playbacks.to_string(),
            detail: "каждый запуск в истории",
            accent: CORAL,
        },
        MetricTile {
            label: "ВРЕМЯ В ГОЛОСАХ",
            value: duration_label(data.voice_seconds),
            detail: "время обработки голосов",
            accent: MINT,
        },
        MetricTile {
            label: "ЗВУКОВ В КОЛЛЕКЦИИ",
            value: data.sound_count.to_string(),
            detail: "самых разных находок",
            accent: SKY,
        },
        MetricTile {
            label: "ГОЛОСОВ ЗА ГОД",
            value: data.voice_count.to_string(),
            detail: "звучали в твоём миксе",
            accent: LILAC,
        },
    ];

    for (row_index, row) in tiles.chunks(columns).enumerate() {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.horizontal(|ui| {
                for (column_index, tile) in row.iter().enumerate() {
                    metric_tile(
                        ui,
                        tile_width,
                        tile,
                        time + (row_index * columns + column_index) as f32 * 0.7,
                    );
                }
            });
        });
        ui.add_space(if row_index + 1 < tiles.len().div_ceil(columns) {
            gap
        } else {
            12.0
        });
    }
}

fn metric_tile(ui: &mut egui::Ui, width: f32, tile: &MetricTile, time: f32) {
    let height = 136.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    let clip = painter.with_clip_rect(rect);
    let p = pal();
    donate::gradient_rounded(
        &clip,
        rect,
        16.0,
        donate::mix(p.card, tile.accent, 0.16),
        donate::mix(p.card, p.bg, 0.28),
    );
    clip.rect_stroke(
        rect,
        16.0,
        Stroke::new(1.0_f32, donate::mix(p.border, tile.accent, 0.42)),
    );
    clip.circle_filled(
        egui::pos2(rect.right() - 4.0, rect.top() + 12.0),
        63.0,
        alpha(tile.accent, 16),
    );
    clip.rect_filled(
        Rect::from_min_size(
            egui::pos2(rect.left() + 16.0, rect.top() + 18.0),
            vec2(4.0, 18.0),
        ),
        2.0,
        tile.accent,
    );
    clip.text(
        egui::pos2(rect.left() + 28.0, rect.top() + 27.0),
        Align2::LEFT_CENTER,
        tile.label,
        FontId::proportional(10.5),
        donate::mix(CREAM, tile.accent, 0.32),
    );
    let pulse = 0.75 + 0.25 * (time * 1.6).sin().abs();
    paint_sparkle(
        &clip,
        egui::pos2(rect.right() - 22.0, rect.top() + 25.0),
        4.0 + pulse * 1.1,
        alpha(tile.accent, 110),
    );
    let count = tile.value.chars().count().max(1) as f32;
    let value_size = (34.0_f32.min((width - 34.0) / (count * 0.61))).max(19.0);
    clip.text(
        egui::pos2(rect.left() + 16.0, rect.top() + 62.0),
        Align2::LEFT_CENTER,
        elide(
            &tile.value,
            ((width - 32.0) / (value_size * 0.56)).max(4.0) as usize,
        ),
        FontId::proportional(value_size),
        CREAM,
    );
    clip.text(
        egui::pos2(rect.left() + 16.0, rect.bottom() - 25.0),
        Align2::LEFT_CENTER,
        elide(tile.detail, ((width - 32.0) / 6.2).max(8.0) as usize),
        FontId::proportional(12.0),
        alpha(p.dim, 230),
    );
    response.on_hover_text(format!("{}: {}", tile.label, tile.value));
}

fn empty_note(ui: &mut egui::Ui, stats_available: bool) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 82.0), Sense::hover());
    let painter = ui.painter();
    let p = pal();
    painter.rect_filled(rect, 14.0, alpha(donate::mix(p.card, GOLD, 0.08), 230));
    painter.rect_stroke(rect, 14.0, Stroke::new(1.0_f32, alpha(GOLD, 45)));
    winter_ui::paint_star(painter, rect.left_center() + vec2(34.0, 0.0), 9.0, GOLD);
    painter.text(
        egui::pos2(rect.left() + 62.0, rect.center().y - 11.0),
        Align2::LEFT_CENTER,
        "Итоги только начинают собираться",
        FontId::proportional(17.0),
        CREAM,
    );
    let message = if stats_available {
        "Запусти любимый голос или звук — и здесь появится твоя история года."
    } else {
        "Локальная статистика сейчас недоступна для записи."
    };
    painter.text(
        egui::pos2(rect.left() + 62.0, rect.center().y + 14.0),
        Align2::LEFT_CENTER,
        message,
        FontId::proportional(12.5),
        p.dim,
    );
    ui.add_space(12.0);
}

#[derive(Clone, Copy)]
enum SpotlightIcon {
    Voice,
    Sound,
}

struct Spotlight<'a> {
    kicker: &'static str,
    name: &'a str,
    value: String,
    detail: String,
    accent: Color32,
    icon: SpotlightIcon,
}

fn spotlights(ui: &mut egui::Ui, data: &RecapData, time: f32) {
    let width = ui.available_width();
    let voice_spotlight = if let Some(voice) = data.top_voice.as_ref() {
        let (value, detail) = if voice.processed_seconds > 0 {
            let share = if data.voice_seconds > 0 {
                voice.processed_seconds as f32 / data.voice_seconds as f32 * 100.0
            } else {
                0.0
            };
            (
                duration_label(voice.processed_seconds),
                format!(
                    "{} · {:.0}% времени в голосах",
                    count_label(voice.activations, "включение", "включения", "включений"),
                    share
                ),
            )
        } else {
            (
                count_label(voice.activations, "включение", "включения", "включений"),
                "главный голос твоего года".to_owned(),
            )
        };
        Spotlight {
            kicker: "ГОЛОС ГОДА",
            name: &voice.name,
            value,
            detail,
            accent: MINT,
            icon: SpotlightIcon::Voice,
        }
    } else {
        Spotlight {
            kicker: "ГОЛОС ГОДА",
            name: "Пока тихо",
            value: "—".to_owned(),
            detail: "Включи любимый голос — он появится здесь".to_owned(),
            accent: MINT,
            icon: SpotlightIcon::Voice,
        }
    };
    let sound_spotlight = if let Some(sound) = data.top_sound.as_ref() {
        let share = if data.sound_playbacks > 0 {
            sound.playbacks as f32 / data.sound_playbacks as f32 * 100.0
        } else {
            0.0
        };
        Spotlight {
            kicker: "ЗВУК ГОДА",
            name: &sound.name,
            value: count_label(sound.playbacks, "запуск", "запуска", "запусков"),
            detail: format!("{share:.0}% всех звуков года"),
            accent: CORAL,
            icon: SpotlightIcon::Sound,
        }
    } else {
        Spotlight {
            kicker: "ЗВУК ГОДА",
            name: "Пока тихо",
            value: "—".to_owned(),
            detail: "Запусти звук из Soundpad — он появится здесь".to_owned(),
            accent: CORAL,
            icon: SpotlightIcon::Sound,
        }
    };

    if width >= 820.0 {
        let gap = 12.0;
        let card_width = (width - gap) * 0.5;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.horizontal(|ui| {
                spotlight_card(ui, card_width, &voice_spotlight, time);
                spotlight_card(ui, card_width, &sound_spotlight, time + 1.4);
            });
        });
    } else {
        spotlight_card(ui, width, &voice_spotlight, time);
        ui.add_space(12.0);
        spotlight_card(ui, width, &sound_spotlight, time + 1.4);
    }
    ui.add_space(12.0);
}

fn spotlight_card(ui: &mut egui::Ui, width: f32, item: &Spotlight<'_>, time: f32) {
    let height = 184.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    let clip = painter.with_clip_rect(rect);
    let p = pal();
    gradient_quad(
        &clip,
        rect,
        18.0,
        donate::mix(p.card, item.accent, 0.22),
        donate::mix(p.card, p.bg, 0.15),
        donate::mix(p.bg, item.accent, 0.08),
        donate::mix(p.card, p.bg, 0.35),
    );
    clip.rect_stroke(
        rect,
        18.0,
        Stroke::new(1.1_f32, donate::mix(p.border, item.accent, 0.56)),
    );
    clip.circle_filled(
        egui::pos2(rect.right() + 8.0, rect.top() + 20.0),
        96.0,
        alpha(item.accent, 17),
    );
    clip.circle_filled(
        egui::pos2(rect.left() + 39.0, rect.top() + 46.0),
        23.0,
        alpha(item.accent, 28),
    );
    clip.circle_stroke(
        egui::pos2(rect.left() + 39.0, rect.top() + 46.0),
        23.0,
        Stroke::new(1.2_f32, alpha(item.accent, 135)),
    );
    paint_spotlight_icon(
        &clip,
        egui::pos2(rect.left() + 39.0, rect.top() + 46.0),
        item.icon,
        item.accent,
    );
    clip.text(
        egui::pos2(rect.left() + 76.0, rect.top() + 27.0),
        Align2::LEFT_CENTER,
        item.kicker,
        FontId::proportional(10.5),
        donate::mix(CREAM, item.accent, 0.34),
    );
    clip.text(
        egui::pos2(rect.left() + 76.0, rect.top() + 55.0),
        Align2::LEFT_CENTER,
        elide(item.name, ((width - 104.0) / 14.2).max(8.0) as usize),
        FontId::proportional(25.0),
        CREAM,
    );
    clip.text(
        egui::pos2(rect.left() + 76.0, rect.top() + 94.0),
        Align2::LEFT_CENTER,
        elide(&item.value, ((width - 100.0) / 11.0).max(8.0) as usize),
        FontId::proportional(20.0),
        item.accent,
    );
    clip.text(
        egui::pos2(rect.left() + 76.0, rect.top() + 122.0),
        Align2::LEFT_CENTER,
        elide(&item.detail, ((width - 104.0) / 6.2).max(12.0) as usize),
        FontId::proportional(12.0),
        alpha(p.dim, 230),
    );

    for index in 0..12 {
        let x = rect.right() - 148.0 + index as f32 * 10.0;
        let wave = 0.45 + 0.55 * (time * 1.8 + index as f32 * 0.62).sin().abs();
        let bar_height = 5.0 + wave * 24.0;
        clip.rect_filled(
            Rect::from_center_size(egui::pos2(x, rect.bottom() - 27.0), vec2(5.0, bar_height)),
            2.5,
            alpha(item.accent, 100),
        );
    }
}

fn paint_spotlight_icon(painter: &Painter, center: Pos2, icon: SpotlightIcon, color: Color32) {
    let stroke = Stroke::new(1.8_f32, color);
    match icon {
        SpotlightIcon::Voice => {
            painter.rect_stroke(
                Rect::from_center_size(center - vec2(0.0, 2.0), vec2(8.0, 13.0)),
                4.0,
                stroke,
            );
            painter.line_segment([center + vec2(-7.0, 2.0), center + vec2(-3.0, 6.0)], stroke);
            painter.line_segment([center + vec2(7.0, 2.0), center + vec2(3.0, 6.0)], stroke);
            painter.line_segment([center + vec2(-3.0, 6.0), center + vec2(3.0, 6.0)], stroke);
            painter.line_segment([center + vec2(0.0, 6.0), center + vec2(0.0, 10.0)], stroke);
            painter.line_segment(
                [center + vec2(-4.0, 10.0), center + vec2(4.0, 10.0)],
                stroke,
            );
        }
        SpotlightIcon::Sound => {
            for (x, height) in [
                (-8.0, 7.0),
                (-4.0, 13.0),
                (0.0, 18.0),
                (4.0, 12.0),
                (8.0, 7.0),
            ] {
                painter.line_segment(
                    [
                        center + vec2(x, -height * 0.5),
                        center + vec2(x, height * 0.5),
                    ],
                    stroke,
                );
            }
        }
    }
}

struct Ranking<'a> {
    kicker: &'static str,
    title: &'static str,
    rows: &'a [RankRow],
    accent: Color32,
}

fn rankings(ui: &mut egui::Ui, data: &RecapData, time: f32) {
    let width = ui.available_width();
    let voices = Ranking {
        kicker: "ЧАРТ ГОЛОСОВ",
        title: "Голоса года",
        rows: &data.voice_rows,
        accent: MINT,
    };
    let sounds = Ranking {
        kicker: "ЧАРТ ЗВУКОВ",
        title: "Звуки года",
        rows: &data.sound_rows,
        accent: CORAL,
    };
    if width >= 820.0 {
        let gap = 12.0;
        let card_width = (width - gap) * 0.5;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.horizontal(|ui| {
                ranking_card(ui, card_width, &voices, time);
                ranking_card(ui, card_width, &sounds, time + 0.9);
            });
        });
    } else {
        ranking_card(ui, width, &voices, time);
        ui.add_space(12.0);
        ranking_card(ui, width, &sounds, time + 0.9);
    }
    ui.add_space(12.0);
}

fn ranking_card(ui: &mut egui::Ui, width: f32, ranking: &Ranking<'_>, time: f32) {
    let row_count = ranking.rows.len().max(1);
    let height = 86.0 + row_count as f32 * 58.0 + 10.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    let clip = painter.with_clip_rect(rect);
    let p = pal();
    donate::gradient_rounded(
        &clip,
        rect,
        18.0,
        donate::mix(p.card, ranking.accent, 0.12),
        donate::mix(p.card, p.bg, 0.23),
    );
    clip.rect_stroke(
        rect,
        18.0,
        Stroke::new(1.0_f32, donate::mix(p.border, ranking.accent, 0.42)),
    );
    clip.text(
        egui::pos2(rect.left() + 18.0, rect.top() + 21.0),
        Align2::LEFT_CENTER,
        ranking.kicker,
        FontId::proportional(10.0),
        donate::mix(CREAM, ranking.accent, 0.35),
    );
    clip.text(
        egui::pos2(rect.left() + 18.0, rect.top() + 47.0),
        Align2::LEFT_CENTER,
        ranking.title,
        FontId::proportional(24.0),
        CREAM,
    );
    let badge = Rect::from_min_size(
        egui::pos2(rect.right() - 69.0, rect.top() + 27.0),
        vec2(51.0, 23.0),
    );
    clip.rect_filled(badge, 11.5, alpha(ranking.accent, 25));
    clip.rect_stroke(badge, 11.5, Stroke::new(1.0_f32, alpha(ranking.accent, 85)));
    clip.text(
        badge.center(),
        Align2::CENTER_CENTER,
        "ТОП-5",
        FontId::proportional(10.0),
        ranking.accent,
    );
    clip.line_segment(
        [
            egui::pos2(rect.left() + 18.0, rect.top() + 72.0),
            egui::pos2(rect.right() - 18.0, rect.top() + 72.0),
        ],
        Stroke::new(1.0_f32, alpha(p.border, 180)),
    );

    if ranking.rows.is_empty() {
        clip.circle_filled(
            rect.center() + vec2(0.0, 22.0),
            28.0,
            alpha(ranking.accent, 16),
        );
        paint_sparkle(
            &clip,
            rect.center() + vec2(0.0, 15.0),
            7.0 + (time * 1.5).sin().abs() * 1.5,
            alpha(ranking.accent, 130),
        );
        clip.text(
            rect.center() + vec2(0.0, 46.0),
            Align2::CENTER_CENTER,
            "Здесь появится твой топ",
            FontId::proportional(13.0),
            p.dim,
        );
        return;
    }

    let max_amount = ranking.rows[0].amount.max(1) as f32;
    for (index, row) in ranking.rows.iter().enumerate() {
        let row_rect = Rect::from_min_size(
            egui::pos2(rect.left() + 14.0, rect.top() + 82.0 + index as f32 * 58.0),
            vec2(rect.width() - 28.0, 52.0),
        );
        let medal = match index {
            0 => GOLD,
            1 => SILVER,
            2 => BRONZE,
            _ => p.dim,
        };
        let tinted = donate::mix(p.card, medal, if index < 3 { 0.11 } else { 0.03 });
        clip.rect_filled(row_rect, 10.0, alpha(donate::mix(tinted, p.bg, 0.18), 235));
        clip.rect_stroke(
            row_rect,
            10.0,
            Stroke::new(
                if index == 0 { 1.2_f32 } else { 0.8 },
                alpha(
                    donate::mix(p.border, medal, if index < 3 { 0.42 } else { 0.12 }),
                    190,
                ),
            ),
        );
        let medal_center = row_rect.left_center() + vec2(23.0, -1.0);
        clip.circle_filled(
            medal_center,
            12.5,
            alpha(medal, if index < 3 { 34 } else { 18 }),
        );
        clip.circle_stroke(
            medal_center,
            12.5,
            Stroke::new(1.2_f32, alpha(medal, if index < 3 { 160 } else { 70 })),
        );
        clip.text(
            medal_center,
            Align2::CENTER_CENTER,
            (index + 1).to_string(),
            FontId::proportional(12.0),
            if index < 3 { medal } else { alpha(p.dim, 220) },
        );
        clip.text(
            egui::pos2(row_rect.left() + 44.0, row_rect.top() + 18.0),
            Align2::LEFT_CENTER,
            elide(
                &row.name,
                ((row_rect.width() - 154.0) / 8.7).max(8.0) as usize,
            ),
            FontId::proportional(15.5),
            CREAM,
        );
        clip.text(
            egui::pos2(row_rect.left() + 44.0, row_rect.top() + 35.0),
            Align2::LEFT_CENTER,
            elide(
                &row.detail,
                ((row_rect.width() - 148.0) / 5.6).max(12.0) as usize,
            ),
            FontId::proportional(10.5),
            alpha(p.dim, 225),
        );
        clip.text(
            egui::pos2(row_rect.right() - 11.0, row_rect.top() + 22.0),
            Align2::RIGHT_CENTER,
            elide(&row.value, 17),
            FontId::proportional(13.0),
            donate::mix(CREAM, ranking.accent, 0.42),
        );
        let bar = Rect::from_min_size(
            egui::pos2(row_rect.left() + 44.0, row_rect.bottom() - 8.0),
            vec2(row_rect.width() - 56.0, 3.0),
        );
        clip.rect_filled(bar, 1.5, alpha(p.border, 170));
        let fraction = (row.amount as f32 / max_amount).clamp(0.03, 1.0);
        let mut fill = bar;
        fill.set_width(bar.width() * fraction);
        donate::gradient_rounded(
            &clip,
            fill,
            1.5,
            ranking.accent,
            donate::mix(ranking.accent, CREAM, 0.4),
        );
    }
}

#[derive(Clone, Copy)]
enum FactIcon {
    Timer,
    Switch,
    Collection,
    Repeat,
}

struct RecapFact {
    title: &'static str,
    value: String,
    detail: &'static str,
    accent: Color32,
    icon: FactIcon,
}

fn facts(ui: &mut egui::Ui, data: &RecapData, time: f32) {
    let width = ui.available_width();
    let average = if data.voice_activations > 0 {
        duration_label(data.voice_seconds / data.voice_activations)
    } else {
        "—".to_owned()
    };
    let favorite_sound = data
        .top_sound
        .as_ref()
        .map(|sound| sound.name.clone())
        .unwrap_or_else(|| "—".to_owned());
    let favorite_detail = if let Some(sound) = data.top_sound.as_ref() {
        if data.sound_playbacks > 0 {
            match (sound.playbacks as f32 / data.sound_playbacks as f32 * 100.0).round() as u32 {
                100 => "весь год на повторе",
                _ => "чаще всего звучал в эфире",
            }
        } else {
            "главный звук твоего года"
        }
    } else {
        "запусти первый звук из Soundpad"
    };
    let collection = format!(
        "{} · {}",
        count_label(data.sound_count as u64, "звук", "звука", "звуков"),
        count_label(data.voice_count as u64, "голос", "голоса", "голосов")
    );
    let facts = [
        RecapFact {
            title: "СРЕДНЕЕ ВКЛЮЧЕНИЕ",
            value: average,
            detail: "столько в среднем длилась обработка",
            accent: SKY,
            icon: FactIcon::Timer,
        },
        RecapFact {
            title: "ПЕРЕКЛЮЧЕНИЙ ГОЛОСА",
            value: data.voice_activations.to_string(),
            detail: "каждый выбор менял звучание",
            accent: MINT,
            icon: FactIcon::Switch,
        },
        RecapFact {
            title: "КОЛЛЕКЦИЯ ГОДА",
            value: collection,
            detail: "звуки и голоса, которые были с тобой",
            accent: LILAC,
            icon: FactIcon::Collection,
        },
        RecapFact {
            title: "ЛЮБИМЫЙ ЗВУК",
            value: favorite_sound,
            detail: favorite_detail,
            accent: GOLD,
            icon: FactIcon::Repeat,
        },
    ];

    let columns = if width >= 920.0 {
        4
    } else if width >= 520.0 {
        2
    } else {
        1
    };
    let gap = 10.0;
    let rows = facts.len().div_ceil(columns);
    let height = 72.0 + rows as f32 * 118.0 + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    let clip = painter.with_clip_rect(rect);
    let p = pal();
    donate::gradient_rounded(
        &clip,
        rect,
        18.0,
        donate::mix(p.card, LILAC, 0.09),
        donate::mix(p.card, p.bg, 0.23),
    );
    clip.rect_stroke(
        rect,
        18.0,
        Stroke::new(1.0_f32, donate::mix(p.border, LILAC, 0.36)),
    );
    clip.text(
        egui::pos2(rect.left() + 18.0, rect.top() + 21.0),
        Align2::LEFT_CENTER,
        "ТВОЙ ЗВУКОВОЙ ПОЧЕРК",
        FontId::proportional(10.0),
        donate::mix(CREAM, LILAC, 0.40),
    );
    clip.text(
        egui::pos2(rect.left() + 18.0, rect.top() + 47.0),
        Align2::LEFT_CENTER,
        "Маленькие детали большого года",
        FontId::proportional(22.0),
        CREAM,
    );
    paint_sparkle(
        &clip,
        egui::pos2(rect.right() - 28.0, rect.top() + 33.0),
        7.0 + (time * 1.35).sin().abs() * 2.0,
        alpha(GOLD, 120),
    );

    let tile_width = (rect.width() - 36.0 - gap * (columns - 1) as f32) / columns as f32;
    for (index, fact) in facts.iter().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let tile = Rect::from_min_size(
            egui::pos2(
                rect.left() + 18.0 + column as f32 * (tile_width + gap),
                rect.top() + 72.0 + row as f32 * 118.0,
            ),
            vec2(tile_width, 106.0),
        );
        clip.rect_filled(
            tile,
            12.0,
            alpha(donate::mix(p.card, fact.accent, 0.07), 210),
        );
        clip.rect_stroke(
            tile,
            12.0,
            Stroke::new(
                0.9_f32,
                alpha(donate::mix(p.border, fact.accent, 0.30), 170),
            ),
        );
        clip.circle_filled(
            tile.left_top() + vec2(28.0, 28.0),
            17.0,
            alpha(fact.accent, 26),
        );
        paint_fact_icon(
            &clip,
            tile.left_top() + vec2(28.0, 28.0),
            fact.icon,
            fact.accent,
        );
        clip.text(
            egui::pos2(tile.left() + 18.0, tile.top() + 54.0),
            Align2::LEFT_CENTER,
            fact.title,
            FontId::proportional(9.5),
            alpha(p.dim, 240),
        );
        let value_max = ((tile.width() - 36.0) / 9.4).max(8.0) as usize;
        clip.text(
            egui::pos2(tile.left() + 18.0, tile.top() + 73.0),
            Align2::LEFT_CENTER,
            elide(&fact.value, value_max),
            FontId::proportional(17.5),
            CREAM,
        );
        clip.text(
            egui::pos2(tile.left() + 18.0, tile.top() + 93.0),
            Align2::LEFT_CENTER,
            elide(
                fact.detail,
                ((tile.width() - 32.0) / 5.5).max(12.0) as usize,
            ),
            FontId::proportional(10.5),
            alpha(p.dim, 220),
        );
    }
    ui.add_space(12.0);
}

fn paint_fact_icon(painter: &Painter, center: Pos2, icon: FactIcon, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    match icon {
        FactIcon::Timer => {
            painter.circle_stroke(center, 8.0, stroke);
            painter.line_segment([center, center + vec2(0.0, -4.5)], stroke);
            painter.line_segment([center, center + vec2(3.5, 1.5)], stroke);
        }
        FactIcon::Switch => {
            painter.line_segment(
                [center + vec2(-7.0, -3.0), center + vec2(5.0, -3.0)],
                stroke,
            );
            painter.line_segment([center + vec2(2.0, -6.0), center + vec2(5.0, -3.0)], stroke);
            painter.line_segment([center + vec2(2.0, 0.0), center + vec2(5.0, -3.0)], stroke);
            painter.line_segment([center + vec2(7.0, 4.0), center + vec2(-5.0, 4.0)], stroke);
            painter.line_segment([center + vec2(-2.0, 1.0), center + vec2(-5.0, 4.0)], stroke);
            painter.line_segment([center + vec2(-2.0, 7.0), center + vec2(-5.0, 4.0)], stroke);
        }
        FactIcon::Collection => {
            for offset in [vec2(-5.0, -4.0), vec2(3.0, -5.0), vec2(0.0, 4.0)] {
                painter.rect_stroke(
                    Rect::from_center_size(center + offset, vec2(7.0, 7.0)),
                    2.0,
                    stroke,
                );
            }
        }
        FactIcon::Repeat => {
            painter.circle_stroke(center, 7.5, stroke);
            painter.line_segment(
                [center + vec2(-2.0, -8.0), center + vec2(2.0, -6.0)],
                stroke,
            );
            painter.line_segment([center + vec2(2.0, 8.0), center + vec2(-2.0, 6.0)], stroke);
            painter.circle_filled(center, 2.0, color);
        }
    }
}
