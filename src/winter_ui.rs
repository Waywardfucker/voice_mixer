use eframe::egui::{self, vec2, Color32, Mesh, Painter, Pos2, Rect, Stroke};

const BULB_COLORS: [[u8; 3]; 7] = [
    [255, 88, 108],
    [255, 148, 67],
    [255, 222, 104],
    [102, 225, 145],
    [82, 213, 232],
    [116, 145, 255],
    [196, 133, 255],
];

fn rgba(color: [u8; 3], alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color[0], color[1], color[2], alpha)
}

fn hash01(mut value: f32) -> f32 {
    value = (value * 12.9898).sin() * 43758.5453;
    value - value.floor()
}

pub fn paint_star(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for index in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + index as f32 * std::f32::consts::TAU / 10.0;
        let distance = if index % 2 == 0 {
            radius
        } else {
            radius * 0.44
        };
        mesh.colored_vertex(center + vec2(angle.cos(), angle.sin()) * distance, color);
    }
    for index in 0..10_u32 {
        mesh.add_triangle(0, 1 + index, 1 + (index + 1) % 10);
    }
    painter.add(mesh);
}

pub fn paint_snowflake(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    rotation: f32,
    color: Color32,
) {
    let stroke = Stroke::new((radius / 4.8).clamp(0.65, 1.55), color);
    for arm in 0..6 {
        let angle = rotation + arm as f32 * std::f32::consts::FRAC_PI_3;
        let direction = vec2(angle.cos(), angle.sin());
        painter.line_segment([center, center + direction * radius], stroke);
        for (fraction, branch) in [(0.52, 0.34), (0.76, 0.23)] {
            let base = center + direction * radius * fraction;
            let branch_length = radius * branch;
            for sign in [-1.0_f32, 1.0] {
                let branch_angle = angle + sign * std::f32::consts::FRAC_PI_3;
                let tip = base + vec2(branch_angle.cos(), branch_angle.sin()) * branch_length;
                painter.line_segment([base, tip], stroke);
            }
        }
    }
    painter.circle_filled(center, (radius * 0.12).max(0.7), color);
}

pub fn paint_title_snowflake(painter: &Painter, center: Pos2, time: f32, color: Color32) {
    let glow = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 30);
    painter.circle_filled(center, 12.0, glow);
    paint_snowflake(painter, center, 6.5, time * 0.14, color);
    paint_star(
        painter,
        center + vec2(11.0, -6.0),
        2.8,
        rgba([255, 224, 138], 220),
    );
}

/// Рисует гирлянду вдоль верхней кромки окна. `avoid_right` оставляет
/// свободной область системных кнопок, чтобы декор не перекрывал управление.
pub fn paint_garland(painter: &Painter, rect: Rect, time: f32, avoid_right: f32) {
    let left = rect.left() + 8.0;
    let right = (rect.right() - avoid_right - 8.0).max(left);
    let width = right - left;
    if width < 190.0 {
        return;
    }

    let count = ((width / 58.0).floor() as usize).clamp(5, 20);
    let step = width / (count.saturating_sub(1)) as f32;
    let hook_span = step * 4.0;
    let curve = |x: f32| {
        let segment = (x - left) / hook_span;
        let phase = (segment - segment.floor()).clamp(0.0, 1.0);
        rect.top() + 3.0 + 10.5 * (4.0 * phase * (1.0 - phase))
    };

    let wire = Color32::from_rgba_unmultiplied(27, 91, 68, 145);
    let mut x = left;
    while x < right {
        let next = (x + 6.0).min(right);
        painter.line_segment(
            [egui::pos2(x, curve(x)), egui::pos2(next, curve(next))],
            Stroke::new(1.25_f32, wire),
        );
        x = next;
    }

    for index in 0..count {
        let x = left + index as f32 * step;
        let cord_y = curve(x);
        let drop = 4.0 + (index % 3) as f32 * 0.65;
        painter.line_segment(
            [egui::pos2(x, cord_y), egui::pos2(x, cord_y + drop)],
            Stroke::new(1.0_f32, wire),
        );
        let bulb = egui::pos2(x, cord_y + drop + 3.6);
        let color = BULB_COLORS[index % BULB_COLORS.len()];
        let pulse =
            0.82 + 0.18 * (time * 2.05 + index as f32 * 0.83 + (index % 3) as f32 * 0.42).sin();
        painter.circle_filled(bulb, 10.0, rgba(color, (15.0 * pulse) as u8));
        painter.circle_filled(bulb, 6.2, rgba(color, (36.0 * pulse) as u8));
        painter.circle_filled(bulb, 3.35, rgba(color, (222.0 * pulse) as u8));
        painter.circle_filled(
            bulb + vec2(-0.9, -0.9),
            1.25,
            Color32::from_rgba_unmultiplied(255, 250, 224, (165.0 * pulse) as u8),
        );
        painter.rect_filled(
            Rect::from_center_size(egui::pos2(x, cord_y + drop + 0.6), vec2(4.6, 4.0)),
            1.2,
            Color32::from_rgb(47, 72, 62),
        );
    }
}

/// Полупрозрачные снежинки на фоне панели. Вызывать до отрисовки элементов
/// панели, тогда карточки и кнопки естественно перекрывают часть декора.
pub fn paint_background_snow(painter: &Painter, rect: Rect, time: f32, salt: f32) {
    if rect.width() < 90.0 || rect.height() < 90.0 {
        return;
    }
    let count = ((rect.width() * rect.height()) / 26_000.0)
        .round()
        .clamp(5.0, 17.0) as usize;
    let travel = rect.height() + 34.0;
    for index in 0..count {
        let seed = index as f32 + salt * 31.0;
        let x = rect.left() + 10.0 + hash01(seed * 1.73) * (rect.width() - 20.0).max(1.0);
        let initial = hash01(seed * 5.31 + 2.1) * travel;
        let speed = 1.1 + hash01(seed * 9.17) * 1.65;
        let y = rect.top() - 16.0 + (initial + time * speed) % travel;
        let radius = 2.4 + hash01(seed * 13.7) * 4.3;
        let alpha = (12.0 + hash01(seed * 17.3) * 16.0) as u8;
        paint_snowflake(
            painter,
            Pos2::new(x, y),
            radius,
            time * 0.025 + seed,
            Color32::from_rgba_unmultiplied(212, 239, 235, alpha),
        );
    }
}

/// Небольшая рисованная ёлка для свободного места внизу боковой панели.
pub fn paint_sidebar_tree(painter: &Painter, rect: Rect) {
    if rect.height() < 74.0 || rect.width() < 92.0 {
        return;
    }
    let clip = painter.with_clip_rect(rect);
    let height = rect.height().min(126.0);
    let scale = height / 126.0;
    let cx = rect.center().x;
    let base = rect.bottom() - 3.0;
    let top = base - 112.0 * scale;

    clip.rect_filled(
        Rect::from_center_size(
            egui::pos2(cx, base - 5.0 * scale),
            vec2(12.0 * scale, 15.0 * scale),
        ),
        2.0,
        Color32::from_rgb(91, 59, 37),
    );

    let layers = [
        (
            top + 32.0 * scale,
            48.0,
            Color32::from_rgb(25, 89, 60),
            Color32::from_rgb(45, 133, 84),
        ),
        (
            top + 20.0 * scale,
            39.0,
            Color32::from_rgb(30, 108, 70),
            Color32::from_rgb(57, 150, 92),
        ),
        (
            top + 8.0 * scale,
            30.0,
            Color32::from_rgb(35, 126, 80),
            Color32::from_rgb(70, 166, 104),
        ),
    ];
    for (index, (layer_top, half_width, fill, edge)) in layers.into_iter().enumerate() {
        let layer_bottom = base - (4.0 + index as f32 * 12.0) * scale;
        let points = vec![
            egui::pos2(cx, layer_top),
            egui::pos2(cx - half_width * scale, layer_bottom),
            egui::pos2(cx + half_width * scale, layer_bottom),
        ];
        clip.add(egui::Shape::convex_polygon(
            points,
            fill,
            Stroke::new(1.1_f32, edge),
        ));
    }

    for (x, y, radius, color) in [
        (-24.0, 20.0, 3.6, [255, 93, 102]),
        (18.0, 27.0, 3.4, [255, 208, 101]),
        (-11.0, 43.0, 3.1, [91, 206, 234]),
        (14.0, 57.0, 3.5, [255, 114, 105]),
        (-4.0, 72.0, 3.0, [255, 214, 112]),
        (22.0, 7.0, 3.4, [190, 132, 255]),
        (-23.0, 5.0, 3.0, [255, 194, 94]),
    ] {
        let ornament = egui::pos2(cx + x * scale, base + (y - 86.0) * scale);
        if rect.contains(ornament) {
            clip.circle_filled(ornament, radius * scale * 1.9, rgba(color, 42));
            clip.circle_filled(ornament, radius * scale, rgba(color, 245));
            clip.circle_filled(
                ornament + vec2(-radius * 0.25, -radius * 0.28),
                (radius * 0.28 * scale).max(0.7),
                Color32::from_rgba_unmultiplied(255, 250, 224, 190),
            );
        }
    }

    clip.circle_filled(
        egui::pos2(cx, top - 4.0 * scale),
        10.5 * scale,
        rgba([255, 205, 99], 28),
    );
    paint_star(
        &clip,
        egui::pos2(cx, top - 4.0 * scale),
        7.2 * scale,
        Color32::from_rgb(255, 214, 108),
    );

    for (offset, radius, alpha) in [
        (-35.0, 7.0, 68),
        (-22.0, 9.0, 92),
        (-6.0, 7.0, 72),
        (12.0, 10.0, 100),
        (29.0, 8.0, 82),
        (40.0, 5.0, 64),
    ] {
        clip.circle_filled(
            egui::pos2(cx + offset * scale, base + 1.0),
            radius * scale,
            Color32::from_rgba_unmultiplied(218, 240, 237, alpha),
        );
    }
}
