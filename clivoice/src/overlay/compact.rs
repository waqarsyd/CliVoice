//! The minimized form of the Windows voice window.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, StrokeKind, Vec2, ViewportCommand, vec2};

use super::{
    Activity, CaptureState, SIZE, Shown, paint_light_field, paint_microphone, paint_voice_icon,
    usable_screen,
};

const ORB: f32 = 60.;
const PILL: f32 = 252.;
const EDGE_INSET: f32 = 12.;
const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Left,
    Right,
}

pub(super) enum Action {
    Restore,
    ChooseVoice,
    ToggleMute,
    End,
}

pub(super) struct Compact {
    /// Window positions are kept in desktop pixels across monitors.
    full_position: Pos2,
    orb: Pos2,
    edge: Edge,
    expanded: Option<Instant>,
    dragging: bool,
    snap: Option<Pos2>,
}

impl Compact {
    pub(super) fn new(ctx: &egui::Context) -> Option<Self> {
        let full = window_pixels(ctx)?;
        let native = native_scale(ctx);
        let size = ORB * native;
        let near = full.center() - Vec2::splat(size / 2.);
        let (edge, orb) = dock(near, usable_screen(full)?, size, EDGE_INSET * native);
        Some(Self {
            full_position: full.min,
            orb,
            edge,
            expanded: None,
            dragging: false,
            snap: None,
        })
    }

    pub(super) fn restore(self, ctx: &egui::Context, scale: f32) {
        let size = SIZE * scale * native_scale(ctx);
        let full = Rect::from_min_size(self.full_position, size);
        let position = usable_screen(full).map_or(full.min, |screen| {
            clamp_to_screen(full.min, size, screen, 0.)
        });
        set_window(ctx, Rect::from_min_size(position, size));
        ctx.set_zoom_factor(scale);
        ctx.request_repaint();
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, shown: Shown) -> Option<Action> {
        if ctx.zoom_factor() != 1. {
            ctx.set_zoom_factor(1.);
        }
        if self.expanded.is_some_and(|at| {
            ctx.input(|i| {
                i.key_pressed(egui::Key::Escape)
                    || i.viewport().focused == Some(false)
                        && at.elapsed() > Duration::from_millis(160)
            })
        }) {
            self.expanded = None;
        }

        let phase = ctx.animate_bool_with_time_and_easing(
            egui::Id::new("compact-width"),
            self.expanded.is_some(),
            0.22,
            egui::emath::easing::cubic_out,
        );
        let native = native_scale(ctx);
        let orb_size = ORB * native;
        let width = egui::lerp(ORB..=PILL, phase) * native;
        let action = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.draw(ui, shown, width, orb_size))
            .inner;

        // Windows owns the position while its native drag is in progress.
        if self.dragging {
            ctx.request_repaint_after(FRAME);
            return action;
        }
        if let Some(to) = self.snap {
            let dt = ctx.input(|i| i.stable_dt.clamp(0., 0.06));
            self.orb = self.orb.lerp(to, 1. - (-dt / 0.055).exp());
            if self.orb.distance(to) < 0.75 {
                self.orb = to;
                self.snap = None;
            }
        }
        let size = vec2(width, orb_size);
        let mut position = match self.edge {
            Edge::Left => self.orb,
            Edge::Right => self.orb - vec2(width - orb_size, 0.),
        };
        if let Some(screen) = usable_screen(Rect::from_min_size(self.orb, Vec2::splat(orb_size))) {
            position = clamp_to_screen(position, size, screen, 0.);
        }
        set_window(ctx, Rect::from_min_size(position, size));
        let active = matches!(shown.activity, Activity::Hearing | Activity::Speaking);
        let delay = if self.snap.is_some() || phase > 0. && phase < 1. || active {
            FRAME
        } else if shown.capture == CaptureState::Muted {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(33)
        };
        ctx.request_repaint_after(delay);
        action
    }

    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        shown: Shown,
        width: f32,
        orb_size: f32,
    ) -> Option<Action> {
        let ctx = ui.ctx().clone();
        let pixels_per_point = ctx.pixels_per_point();
        let orb_width = orb_size / pixels_per_point;
        let available = ui.max_rect();
        let size = vec2(width / pixels_per_point, orb_width).min(available.size());
        let origin = match self.edge {
            Edge::Left => available.min,
            Edge::Right => available.right_top() - vec2(size.x, 0.),
        };
        // A one-pixel margin keeps the edge antialiasing inside the viewport.
        let surface = Rect::from_min_size(origin, size).shrink(0.75 / pixels_per_point);
        let muted = shown.capture == CaptureState::Muted;
        let (_, tint, rate, _) = if muted {
            Activity::Muted
        } else {
            shown.activity
        }
        .style();
        let level = shown.level.max(crate::audio::output_level()) as f32 / 31.;
        paint_light_field(
            ui,
            surface,
            (tint, rate, level),
            surface.height() / 2.,
            [30, 16],
            239,
        );
        ui.painter().rect_stroke(
            surface,
            surface.height() / 2.,
            Stroke::new(0.8, tint.gamma_multiply(0.58)),
            StrokeKind::Inside,
        );

        let orb_center = surface.center()
            + vec2(
                match self.edge {
                    Edge::Left => (orb_width - surface.width()).min(0.) / 2.,
                    Edge::Right => (surface.width() - orb_width).max(0.) / 2.,
                },
                0.,
            );
        let orb = ui
            .interact(
                Rect::from_center_size(orb_center, Vec2::splat(orb_width - 2.)),
                ui.id().with("voice-orb"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(if self.expanded.is_some() {
                "Collapse voice controls"
            } else if shown.log {
                "Open voice controls • development log on"
            } else {
                "Open voice controls • development log off"
            });
        let orb_label = if self.expanded.is_some() {
            "Collapse voice controls"
        } else {
            "Open voice controls"
        };
        orb.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, orb_label));
        if orb.has_focus() || orb.hovered() {
            ui.painter().circle_stroke(
                orb_center,
                orb_width / 2. - 3.,
                Stroke::new(
                    1.,
                    tint.gamma_multiply(if orb.has_focus() { 0.9 } else { 0.4 }),
                ),
            );
        }
        let time = ui.input(|i| i.time) as f32;
        let amplitude = if muted { 0. } else { 0.35 + 0.65 * level };
        for bar in -2_i32..=2 {
            let center = orb_center + vec2(bar as f32 * 5., 0.);
            let motion = 0.72 + 0.28 * (time * (2. + rate) + bar as f32).sin();
            let height = 3. + (19. - bar.abs() as f32 * 4.) * motion * amplitude;
            ui.painter().rect_filled(
                Rect::from_center_size(center, vec2(2.5, height)),
                1.25,
                Color32::WHITE,
            );
        }
        if shown.log {
            ui.painter().circle_filled(
                orb_center + vec2(15., -15.),
                2.6,
                Color32::from_rgb(255, 176, 64),
            );
        }
        if orb.drag_started() {
            self.snap = None;
            self.dragging = true;
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if self.dragging {
            if orb.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                self.dragging = false;
                self.expanded = None;
                if let Some(window) = window_pixels(&ctx) {
                    self.orb = match self.edge {
                        Edge::Left => window.min,
                        Edge::Right => window.right_top() - vec2(orb_size, 0.),
                    };
                }
                self.snap_to_edge(orb_size, native_scale(&ctx));
            }
        } else if orb.clicked() {
            if self.expanded.take().is_none() {
                self.expanded = Some(Instant::now());
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            ctx.request_repaint();
        }

        // Wait until the controls fit in the real native viewport during the morph.
        if self.expanded.is_none() || surface.width() < PILL * orb_width / ORB - 3. {
            return None;
        }
        let start = surface.left()
            + if self.edge == Edge::Left {
                orb_width
            } else {
                0.
            };
        let slot = (surface.width() - orb_width) / 4.;
        let at = |index: f32| Pos2::new(start + slot * (index + 0.5), surface.center().y);
        let center = at(0.);
        let add = control(ui, "restore", center, "Restore full voice window", None);
        let ink = Stroke::new(1.65, Color32::WHITE);
        ui.painter()
            .line_segment([center - vec2(5., 0.), center + vec2(5., 0.)], ink);
        ui.painter()
            .line_segment([center - vec2(0., 5.), center + vec2(0., 5.)], ink);

        let center = at(1.);
        let choose_voice = control(ui, "choose-voice", center, "Choose voice", None);
        paint_voice_icon(ui.painter(), center);

        let mic_label = if muted {
            "Unmute microphone"
        } else {
            "Mute microphone"
        };
        let red = Color32::from_rgb(205, 53, 73);
        let center = at(2.);
        let mic = control(ui, "microphone", center, mic_label, muted.then_some(red));
        paint_microphone(ui.painter(), center, muted, red);

        let center = at(3.);
        let end = control(ui, "end", center, "End voice conversation", None);
        for offset in [vec2(4.5, 4.5), vec2(4.5, -4.5)] {
            ui.painter()
                .line_segment([center - offset, center + offset], ink);
        }
        if add {
            Some(Action::Restore)
        } else if choose_voice {
            Some(Action::ChooseVoice)
        } else if mic {
            Some(Action::ToggleMute)
        } else if end {
            Some(Action::End)
        } else {
            None
        }
    }

    fn snap_to_edge(&mut self, size: f32, native: f32) {
        if let Some(screen) = usable_screen(Rect::from_min_size(self.orb, Vec2::splat(size))) {
            let (edge, position) = dock(self.orb, screen, size, EDGE_INSET * native);
            self.edge = edge;
            self.snap = Some(position);
        }
    }
}

fn control(ui: &mut egui::Ui, id: &str, center: Pos2, label: &str, color: Option<Color32>) -> bool {
    let button = ui
        .interact(
            Rect::from_center_size(center, Vec2::splat(41.)),
            ui.id().with(id),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let background =
        color.unwrap_or_else(|| Color32::from_white_alpha(if button.hovered() { 54 } else { 27 }));
    ui.painter().circle_filled(center, 18., background);
    if button.has_focus() {
        ui.painter().circle_stroke(
            center,
            19.,
            Stroke::new(1., Color32::from_rgb(166, 199, 255)),
        );
    }
    button.clicked()
}

fn dock(orb: Pos2, screen: Rect, size: f32, inset: f32) -> (Edge, Pos2) {
    let edge = if orb.x + size / 2. <= screen.center().x {
        Edge::Left
    } else {
        Edge::Right
    };
    let x = match edge {
        Edge::Left => screen.left() + inset,
        Edge::Right => screen.right() - inset - size,
    };
    (
        edge,
        clamp_to_screen(Pos2::new(x, orb.y), Vec2::splat(size), screen, inset),
    )
}

fn clamp_to_screen(origin: Pos2, size: Vec2, screen: Rect, inset: f32) -> Pos2 {
    let min = screen.min + Vec2::splat(inset);
    let max = (screen.max - size - Vec2::splat(inset)).max(min);
    origin.clamp(min, max)
}

fn native_scale(ctx: &egui::Context) -> f32 {
    ctx.native_pixels_per_point()
        .unwrap_or(ctx.pixels_per_point() / ctx.zoom_factor())
}

fn window_pixels(ctx: &egui::Context) -> Option<Rect> {
    ctx.input(|i| {
        i.viewport()
            .outer_rect
            .map(|rect| rect * i.pixels_per_point)
    })
}

fn set_window(ctx: &egui::Context, desired: Rect) {
    let pixels_per_point = ctx.pixels_per_point();
    let current = window_pixels(ctx);
    if current.is_none_or(|current| (current.size() - desired.size()).abs().max_elem() > 1.) {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(
            desired.size() / pixels_per_point,
        ));
    }
    if current.is_none_or(|current| (current.min - desired.min).abs().max_elem() > 1.) {
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(
            desired.min / pixels_per_point,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orb_docks_to_the_nearest_edge_and_stays_above_the_taskbar() {
        let screen = Rect::from_min_max(Pos2::new(-1600., -80.), Pos2::new(0., 820.));
        assert_eq!(
            dock(Pos2::new(-1220., -180.), screen, 60., 12.),
            (Edge::Left, Pos2::new(-1588., -68.))
        );
        assert_eq!(
            dock(Pos2::new(-260., 890.), screen, 60., 12.),
            (Edge::Right, Pos2::new(-72., 748.))
        );
    }
}
