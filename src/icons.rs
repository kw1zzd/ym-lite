//! Crisp procedural vector icons drawn directly via `egui::Painter`.

use std::f32::consts::TAU;

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

pub fn paint_play(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.42;
    let pts = vec![
        Pos2::new(center.x - r * 0.55, center.y - r * 0.85),
        Pos2::new(center.x + r * 0.95, center.y),
        Pos2::new(center.x - r * 0.55, center.y + r * 0.85),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn paint_pause(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let w = (size * 0.22).max(2.0);
    let h = size * 0.72;
    let gap = size * 0.16;
    let left = Rect::from_center_size(Pos2::new(center.x - gap - w * 0.5, center.y), Vec2::new(w, h));
    let right = Rect::from_center_size(Pos2::new(center.x + gap + w * 0.5, center.y), Vec2::new(w, h));
    painter.rect_filled(left, 1.5, color);
    painter.rect_filled(right, 1.5, color);
}

pub fn paint_prev(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.36;
    let bar_w = (size * 0.14).max(1.8);
    let bar_x = center.x - r * 0.85;
    painter.rect_filled(
        Rect::from_center_size(Pos2::new(bar_x, center.y), Vec2::new(bar_w, r * 1.6)),
        1.0,
        color,
    );
    let pts = vec![
        Pos2::new(center.x + r * 0.85, center.y - r * 0.8),
        Pos2::new(center.x - r * 0.5, center.y),
        Pos2::new(center.x + r * 0.85, center.y + r * 0.8),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn paint_next(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.36;
    let bar_w = (size * 0.14).max(1.8);
    let bar_x = center.x + r * 0.85;
    painter.rect_filled(
        Rect::from_center_size(Pos2::new(bar_x, center.y), Vec2::new(bar_w, r * 1.6)),
        1.0,
        color,
    );
    let pts = vec![
        Pos2::new(center.x - r * 0.85, center.y - r * 0.8),
        Pos2::new(center.x + r * 0.5, center.y),
        Pos2::new(center.x - r * 0.85, center.y + r * 0.8),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn paint_heart(painter: &egui::Painter, center: Pos2, size: f32, filled: bool, color: Color32) {
    let s = size * 0.42;
    let mut pts = Vec::with_capacity(28);
    for i in 0..28 {
        let t = (i as f32 / 28.0) * TAU;
        let x = 16.0 * t.sin().powi(3);
        let y = -(13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos());
        pts.push(Pos2::new(center.x + x * s / 16.0, center.y + y * s / 16.0));
    }
    if filled {
        painter.add(egui::Shape::convex_polygon(
            pts.clone(),
            color,
            Stroke::new(1.0, color),
        ));
        // Classic two-lobe heart fill over convex hull notch using two circles
        let lobe_r = s * 0.46;
        painter.circle_filled(
            Pos2::new(center.x - s * 0.40, center.y - s * 0.24),
            lobe_r,
            color,
        );
        painter.circle_filled(
            Pos2::new(center.x + s * 0.40, center.y - s * 0.24),
            lobe_r,
            color,
        );
        let tri = vec![
            Pos2::new(center.x - s * 0.82, center.y - s * 0.05),
            Pos2::new(center.x + s * 0.82, center.y - s * 0.05),
            Pos2::new(center.x, center.y + s * 0.92),
        ];
        painter.add(egui::Shape::convex_polygon(tri, color, Stroke::NONE));
    } else {
        painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, color)));
    }
}

pub fn paint_volume(painter: &egui::Painter, center: Pos2, size: f32, level: f32, color: Color32) {
    let s = size * 0.4;
    // Speaker body
    let body = vec![
        Pos2::new(center.x - s * 0.9, center.y - s * 0.32),
        Pos2::new(center.x - s * 0.4, center.y - s * 0.32),
        Pos2::new(center.x + s * 0.1, center.y - s * 0.72),
        Pos2::new(center.x + s * 0.1, center.y + s * 0.72),
        Pos2::new(center.x - s * 0.4, center.y + s * 0.32),
        Pos2::new(center.x - s * 0.9, center.y + s * 0.32),
    ];
    painter.add(egui::Shape::convex_polygon(body, color, Stroke::NONE));

    if level <= 0.01 {
        let x1 = Pos2::new(center.x + s * 0.35, center.y - s * 0.35);
        let x2 = Pos2::new(center.x + s * 0.9, center.y + s * 0.35);
        let x3 = Pos2::new(center.x + s * 0.35, center.y + s * 0.35);
        let x4 = Pos2::new(center.x + s * 0.9, center.y - s * 0.35);
        painter.line_segment([x1, x2], Stroke::new(1.5, color));
        painter.line_segment([x3, x4], Stroke::new(1.5, color));
        return;
    }

    let arc = |radius: f32| {
        let mut pts = Vec::with_capacity(9);
        for i in 0..=8 {
            let a = -0.65 + (i as f32 / 8.0) * 1.3;
            pts.push(Pos2::new(
                center.x + s * 0.15 + radius * a.cos(),
                center.y + radius * a.sin(),
            ));
        }
        painter.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
    };
    arc(s * 0.42);
    if level > 0.45 {
        arc(s * 0.76);
    }
}

pub fn paint_tray_down(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let s = size * 0.38;
    let stroke = Stroke::new(1.6, color);
    // Tray cradle at bottom
    painter.add(egui::Shape::line(
        vec![
            Pos2::new(center.x - s, center.y + s * 0.35),
            Pos2::new(center.x - s, center.y + s * 0.85),
            Pos2::new(center.x + s, center.y + s * 0.85),
            Pos2::new(center.x + s, center.y + s * 0.35),
        ],
        stroke,
    ));
    // Down arrow
    painter.line_segment(
        [
            Pos2::new(center.x, center.y - s * 0.85),
            Pos2::new(center.x, center.y + s * 0.35),
        ],
        stroke,
    );
    painter.add(egui::Shape::line(
        vec![
            Pos2::new(center.x - s * 0.45, center.y - s * 0.08),
            Pos2::new(center.x, center.y + s * 0.38),
            Pos2::new(center.x + s * 0.45, center.y - s * 0.08),
        ],
        stroke,
    ));
}

pub fn paint_minimize(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let s = size * 0.34;
    painter.line_segment(
        [
            Pos2::new(center.x - s, center.y),
            Pos2::new(center.x + s, center.y),
        ],
        Stroke::new(1.5, color),
    );
}

pub fn paint_close(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let s = size * 0.32;
    let stroke = Stroke::new(1.5, color);
    painter.line_segment(
        [
            Pos2::new(center.x - s, center.y - s),
            Pos2::new(center.x + s, center.y + s),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x - s, center.y + s),
            Pos2::new(center.x + s, center.y - s),
        ],
        stroke,
    );
}

pub fn paint_spinner(painter: &egui::Painter, center: Pos2, radius: f32, time: f64, color: Color32) {
    let start = (time * 5.0) as f32;
    let span = TAU * 0.65;
    let mut pts = Vec::with_capacity(18);
    for i in 0..=17 {
        let a = start + (i as f32 / 17.0) * span;
        pts.push(Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin()));
    }
    painter.add(egui::Shape::line(pts, Stroke::new(2.0, color)));
}

pub fn paint_eq_bars(
    painter: &egui::Painter,
    rect: Rect,
    time: f64,
    playing: bool,
    color: Color32,
) {
    let bar_count = 4;
    let bar_w = 2.6;
    let gap = 2.2;
    let total_w = bar_count as f32 * bar_w + (bar_count - 1) as f32 * gap;
    let start_x = rect.center().x - total_w * 0.5;
    let max_h = rect.height() * 0.72;
    let bottom = rect.center().y + max_h * 0.5;

    for i in 0..bar_count {
        let phase = i as f64 * 1.45;
        let norm = if playing {
            let s1 = ((time * 5.2 + phase).sin() * 0.5 + 0.5) as f32;
            let s2 = ((time * 8.1 + phase * 1.7).cos() * 0.5 + 0.5) as f32;
            0.25 + 0.75 * (s1 * 0.6 + s2 * 0.4)
        } else {
            0.28 + (i as f32 % 2.0) * 0.14
        };
        let h = (max_h * norm).max(3.0);
        let x = start_x + i as f32 * (bar_w + gap);
        let bar_rect = Rect::from_min_max(Pos2::new(x, bottom - h), Pos2::new(x + bar_w, bottom));
        painter.rect_filled(bar_rect, 1.3, color);
    }
}

pub fn paint_music_note(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let s = size * 0.38;
    painter.circle_filled(Pos2::new(center.x - s * 0.35, center.y + s * 0.45), s * 0.34, color);
    painter.line_segment(
        [
            Pos2::new(center.x - s * 0.08, center.y + s * 0.42),
            Pos2::new(center.x - s * 0.08, center.y - s * 0.75),
        ],
        Stroke::new(2.0, color),
    );
    painter.line_segment(
        [
            Pos2::new(center.x - s * 0.12, center.y - s * 0.75),
            Pos2::new(center.x + s * 0.62, center.y - s * 0.45),
        ],
        Stroke::new(2.2, color),
    );
}
