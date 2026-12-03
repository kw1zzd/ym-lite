//! AMOLED Obsidian theme, ambient color extraction, Mesh gradients, and bounded cover cache.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2, epaint::Mesh};

pub const BG_OBSIDIAN: Color32 = Color32::from_rgb(8, 8, 11);
pub const BG_SURFACE: Color32 = Color32::from_rgb(14, 14, 19);
pub const BG_CARD: Color32 = Color32::from_rgb(20, 20, 27);
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(28, 28, 38);
pub const BG_CARD_ACTIVE: Color32 = Color32::from_rgb(33, 30, 24);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 16);
pub const ACCENT_GOLD: Color32 = Color32::from_rgb(255, 204, 0);
pub const ACCENT_GOLD_SOFT: Color32 = Color32::from_rgb(235, 178, 15);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 243, 247);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(148, 152, 168);
pub const TEXT_DIM: Color32 = Color32::from_rgb(98, 102, 118);

const MAX_CACHED_COVERS: usize = 24;

pub fn apply_premium_theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
        fonts.font_data.insert(
            "segoe_ui".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            fam.insert(0, "segoe_ui".to_owned());
        }
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.scroll.bar_width = 5.0;
    style.spacing.scroll.floating = true;

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_OBSIDIAN;
    visuals.window_fill = BG_OBSIDIAN;
    visuals.extreme_bg_color = Color32::from_rgb(12, 12, 16);
    visuals.faint_bg_color = BG_SURFACE;

    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.inactive.weak_bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = BG_CARD_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_CARD_HOVER;
    visuals.widgets.hovered.bg_stroke =
        Stroke::new(1.0, Color32::from_rgba_premultiplied(255, 255, 255, 36));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);

    visuals.widgets.active.bg_fill = BG_CARD_ACTIVE;
    visuals.widgets.active.weak_bg_fill = BG_CARD_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_GOLD);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, ACCENT_GOLD);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(255, 204, 0, 48);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_GOLD);

    style.visuals = visuals;
    ctx.set_global_style(style);
}

/// Paints a smooth vertical linear gradient using a hardware-accelerated Mesh.
pub fn paint_vertical_gradient(
    painter: &egui::Painter,
    rect: Rect,
    top: Color32,
    bottom: Color32,
) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Paints a soft radial ambient aura centered at `center` with radius `radius`.
pub fn paint_radial_glow(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    color: Color32,
    center_alpha: u8,
) {
    const SEGMENTS: usize = 24;
    let mut mesh = Mesh::default();
    let inner = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), center_alpha);
    let outer = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);

    mesh.colored_vertex(center, inner);
    for i in 0..=SEGMENTS {
        let angle = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let pt = Pos2::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        );
        mesh.colored_vertex(pt, outer);
    }
    for i in 1..=SEGMENTS as u32 {
        mesh.add_triangle(0, i, i + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 { ((x as f32) + ((y as f32) - (x as f32)) * t) as u8 };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Extracts a moody, vibrant accent color from an RGBA image buffer.
pub fn extract_accent_color(rgba: &[u8]) -> Color32 {
    let mut sum_r = 0_u64;
    let mut sum_g = 0_u64;
    let mut sum_b = 0_u64;
    let mut weight_total = 0_u64;

    for px in rgba.chunks_exact(4).step_by(7) {
        let r = px[0] as i32;
        let g = px[1] as i32;
        let b = px[2] as i32;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = max - min;
        // Prefer colorful pixels over dark grays/whites.
        if max > 35 && max < 245 {
            let w = 1 + (sat as u64 / 12);
            sum_r += r as u64 * w;
            sum_g += g as u64 * w;
            sum_b += b as u64 * w;
            weight_total += w;
        }
    }

    if weight_total == 0 {
        return ACCENT_GOLD;
    }

    let mut r = (sum_r / weight_total) as f32;
    let mut g = (sum_g / weight_total) as f32;
    let mut b = (sum_b / weight_total) as f32;

    // Lift dim colors slightly so glow reads cleanly on obsidian background.
    let peak = r.max(g).max(b).max(1.0);
    if peak < 155.0 {
        let scale = 155.0 / peak;
        r = (r * scale).min(240.0);
        g = (g * scale).min(240.0);
        b = (b * scale).min(240.0);
    }

    Color32::from_rgb(r as u8, g as u8, b as u8)
}

pub struct CoverEntry {
    pub texture: egui::TextureHandle,
    pub accent: Color32,
}

/// Bounded LRU-style GPU texture cache for album thumbnails (< 1.2 MB total).
#[derive(Default)]
pub struct CoverCache {
    entries: HashMap<String, CoverEntry>,
    order: VecDeque<String>,
    pending: HashSet<String>,
}

impl CoverCache {
    pub fn get(&self, url: &str) -> Option<&CoverEntry> {
        self.entries.get(url)
    }

    pub fn should_fetch(&mut self, url: &str) -> bool {
        if self.entries.contains_key(url) || self.pending.contains(url) {
            return false;
        }
        self.pending.insert(url.to_owned());
        true
    }

    pub fn insert_bytes(&mut self, ctx: &egui::Context, url: String, bytes: &[u8]) {
        self.pending.remove(&url);
        let Ok(dyn_img) = image::load_from_memory(bytes) else {
            return;
        };
        let rgba = dyn_img.to_rgba8();
        let accent = extract_accent_color(rgba.as_raw());
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let texture = ctx.load_texture(format!("cov:{url}"), color_image, egui::TextureOptions::LINEAR);

        if self.entries.contains_key(&url) {
            self.order.retain(|u| u != &url);
        } else if self.entries.len() >= MAX_CACHED_COVERS
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }

        self.order.push_back(url.clone());
        self.entries.insert(url, CoverEntry { texture, accent });
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.pending.clear();
    }
}

pub struct SeekBarResult {
    pub value: f32,
    pub dragged: bool,
    pub committed: bool,
}

/// Custom-painted ultra-sleek progress bar with hover expansion and glowing scrubber.
pub fn sleek_seek_bar(
    ui: &mut egui::Ui,
    value: f32,
    max_value: f32,
    width: f32,
    accent: Color32,
) -> SeekBarResult {
    let max_val = max_value.max(0.001);
    let desired = Vec2::new(width.max(60.0), 16.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click_and_drag());

    let active = response.hovered() || response.dragged();
    let mut new_value = value;
    if (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let frac = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        new_value = frac * max_val;
    }

    let frac = (new_value / max_val).clamp(0.0, 1.0);
    let painter = ui.painter();

    let track_h = if active { 5.0 } else { 3.0 };
    let track_rect = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), track_h));
    painter.rect_filled(
        track_rect,
        track_h * 0.5,
        Color32::from_rgba_unmultiplied(255, 255, 255, 28),
    );

    let fill_w = rect.width() * frac;
    if fill_w > 0.5 {
        let fill_rect = Rect::from_min_size(track_rect.min, Vec2::new(fill_w, track_h));
        painter.rect_filled(fill_rect, track_h * 0.5, accent);
    }

    if active {
        let thumb_x = rect.left() + fill_w;
        let thumb_pos = Pos2::new(thumb_x, rect.center().y);
        painter.circle_filled(
            thumb_pos,
            8.5,
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 55),
        );
        painter.circle_filled(thumb_pos, 4.8, Color32::WHITE);
    }

    SeekBarResult {
        value: new_value,
        dragged: response.dragged(),
        committed: response.drag_stopped() || (response.clicked() && !response.dragged()),
    }
}

/// Custom-painted sleek mini volume bar.
pub fn sleek_volume_bar(ui: &mut egui::Ui, value: &mut f32, width: f32) -> bool {
    let desired = Vec2::new(width.max(50.0), 16.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let mut changed = false;

    if (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let v = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        if (v - *value).abs() > 0.002 {
            *value = v;
            changed = true;
        }
    }

    let active = response.hovered() || response.dragged();
    let painter = ui.painter();
    let track_h = if active { 4.5 } else { 3.0 };
    let track_rect = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), track_h));
    painter.rect_filled(
        track_rect,
        track_h * 0.5,
        Color32::from_rgba_unmultiplied(255, 255, 255, 28),
    );

    let fill_w = rect.width() * value.clamp(0.0, 1.0);
    if fill_w > 0.5 {
        let fill_rect = Rect::from_min_size(track_rect.min, Vec2::new(fill_w, track_h));
        painter.rect_filled(
            fill_rect,
            track_h * 0.5,
            if active { ACCENT_GOLD } else { TEXT_PRIMARY },
        );
    }

    if active {
        let thumb_pos = Pos2::new(rect.left() + fill_w, rect.center().y);
        painter.circle_filled(thumb_pos, 4.2, Color32::WHITE);
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::{ACCENT_GOLD, extract_accent_color, lerp_color};
    use eframe::egui::Color32;

    #[test]
    fn lerp_color_endpoints() {
        let a = Color32::from_rgb(0, 100, 200);
        let b = Color32::from_rgb(100, 200, 50);
        assert_eq!(lerp_color(a, b, 0.0), a);
        assert_eq!(lerp_color(a, b, 1.0), b);
    }

    #[test]
    fn extract_accent_falls_back_on_dark_image() {
        let dark = vec![10_u8; 4 * 20];
        assert_eq!(extract_accent_color(&dark), ACCENT_GOLD);
    }

    #[test]
    fn extract_accent_picks_vibrant_tint() {
        let mut rgba = Vec::new();
        for _ in 0..32 {
            rgba.extend_from_slice(&[20, 120, 220, 255]);
        }
        let c = extract_accent_color(&rgba);
        assert!(c.b() > c.r());
    }
}
