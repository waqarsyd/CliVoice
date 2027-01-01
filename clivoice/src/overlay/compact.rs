//! The floating voice window on Windows.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2, ViewportCommand, vec2,
};

use super::{
    Activity, CaptureState, PickerAction, Shown, log_badge, paint_light_field, paint_microphone,
    paint_voice_icon, picker_status, selector, usable_screen,
};

pub(super) const ORB: f32 = 60.;
const PILL: f32 = 252.;
const STATUS_PANEL: f32 = 62.;
const PICKER_PANEL: f32 = 123.;
const EDGE_INSET: f32 = 12.;
const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Edge {
    Left,
    #[default]
    Right,
}

pub(super) enum Action {
    ChooseVoice,
    Voice(PickerAction),
    ToggleMute,
    End,
}

pub(super) struct View<'a> {
    pub(super) shown: Shown,
    pub(super) picker: Option<&'a mut crate::picker::Picker>,
    pub(super) error: bool,
}

pub(super) struct Compact {
    /// The orb's position in desktop pixels, independent of its open panels.
    position: Option<Pos2>,
    edge: Edge,
    expanded: Option<Instant>,
    options: bool,
    dragging: bool,
    snapping: bool,
    only_picker: bool,
}

impl Compact {
    pub(super) fn new(storage: Option<&dyn eframe::Storage>, only_picker: bool) -> Self {
        let position = storage
            .and_then(|storage| eframe::get_value::<[f32; 2]>(storage, "orb-position"))
            .filter(|position| position.iter().all(|coordinate| coordinate.is_finite()))
            .map(|[x, y]| Pos2::new(x, y));
        Self {
            position,
            edge: Edge::default(),
            expanded: only_picker.then(Instant::now),
            options: false,
            dragging: false,
            snapping: false,
            only_picker,
        }
    }

    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        if let Some(position) = self.position {
            eframe::set_value(storage, "orb-position", &[position.x, position.y]);
        }
    }

    pub(super) fn open_controls(&mut self) {
        self.expanded = Some(Instant::now());
        self.options = false;
    }

    fn collapse(&mut self) {
        self.expanded = None;
        self.options = false;
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, view: View<'_>) -> Option<Action> {
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if self.only_picker && escape {
            return Some(Action::Voice(PickerAction::Cancel));
        }
        if !self.only_picker
            && self.expanded.is_some_and(|at| {
                escape
                    || ctx.input(|i| i.viewport().focused == Some(false))
                        && at.elapsed() > Duration::from_millis(160)
            })
        {
            self.collapse();
            if view.picker.is_some() {
                ctx.request_repaint();
                return Some(Action::Voice(PickerAction::Cancel));
            }
        }

        if ctx.zoom_factor() != 1. {
            ctx.set_zoom_factor(1.);
        }
        let native = ctx.native_pixels_per_point().unwrap_or(1.);
        let orb_size = ORB * native;
        let current = window_pixels(ctx)?;
        let initial = self.position.unwrap_or(current.min);
        let screen = usable_screen(Rect::from_min_size(initial, Vec2::splat(orb_size)))?;
        let (edge, docked) = dock(initial, screen, orb_size, EDGE_INSET * native);
        if !self.dragging {
            self.edge = edge;
            let position = if self.snapping {
                let dt = ctx.input(|i| i.stable_dt.clamp(0., 0.06));
                initial.lerp(docked, 1. - (-dt / 0.055).exp())
            } else {
                docked
            };
            self.snapping = position.distance(docked) >= 0.75;
            self.position = Some(if self.snapping { position } else { docked });
        }

        let expanded = self.expanded.is_some();
        let panel = if expanded && self.options {
            STATUS_PANEL
        } else if expanded && view.picker.is_some() {
            PICKER_PANEL
        } else {
            0.
        };
        let horizontal = transition(ctx, "orb-width", expanded);
        let vertical = ctx.animate_value_with_time(egui::Id::new("orb-height"), panel, 0.22);
        let size = vec2(egui::lerp(ORB..=PILL, horizontal), ORB + vertical) * native;
        let above = docked.y + (ORB + panel.max(vertical)) * native > screen.bottom();
        let shown = view.shown;
        let action = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.draw(ui, view, size, panel, above))
            .inner;

        if self.dragging {
            if ctx.input(|i| i.pointer.primary_down()) {
                ctx.request_repaint_after(FRAME);
                return action;
            }
            self.dragging = false;
            self.snapping = true;
            self.position = Some(orb_corner(current, self.edge, above, orb_size));
            ctx.request_repaint();
            return action;
        }

        let position = self.position.unwrap_or(docked);
        let offset = vec2(
            if self.edge == Edge::Right {
                size.x - orb_size
            } else {
                0.
            },
            if above { size.y - orb_size } else { 0. },
        );
        let position = clamp_to_screen(position - offset, size, screen, 0.);
        set_window(ctx, Rect::from_min_size(position, size));
        let active = matches!(shown.activity, Activity::Hearing | Activity::Speaking);
        let moving =
            self.snapping || horizontal > 0. && horizontal < 1. || (vertical - panel).abs() > 0.1;
        let delay = if active || moving {
            FRAME
        } else if shown.capture == CaptureState::Muted && !expanded {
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
        view: View<'_>,
        size: Vec2,
        panel_height: f32,
        above: bool,
    ) -> Option<Action> {
        let ctx = ui.ctx().clone();
        let pixels = ctx.pixels_per_point();
        let available = ui.max_rect();
        let size = (size / pixels).min(available.size());
        let native = ctx.native_pixels_per_point().unwrap_or(1.);
        let diameter = ORB * native / pixels;
        let origin = orb_corner(available, self.edge, above, 0.)
            - vec2(
                if self.edge == Edge::Right { size.x } else { 0. },
                if above { size.y } else { 0. },
            );
        let surface = Rect::from_min_size(origin, size).shrink(0.75 / pixels);
        let radius = diameter.min(surface.height()) / 2.;
        let orb = orb_corner(surface, self.edge, above, diameter.min(size.x).min(size.y));
        let center = orb + Vec2::splat(diameter / 2.);
        let shown = view.shown;
        let muted = shown.capture == CaptureState::Muted;
        let (status, tint, rate, _) = if muted {
            Activity::Muted
        } else {
            shown.activity
        }
        .style();
        let status = if view.error && view.picker.is_none() {
            "Control unavailable"
        } else {
            status
        };
        let level = shown.level.max(crate::audio::output_level()) as f32 / 31.;
        paint_light_field(ui, surface, (tint, rate, level), radius, [30, 16], 239);
        ui.painter().rect_stroke(
            surface,
            radius,
            Stroke::new(0.8, tint.gamma_multiply(0.6)),
            StrokeKind::Inside,
        );

        let orb_label = if self.expanded.is_some() {
            "Collapse voice controls"
        } else {
            "Open voice controls"
        };
        let orb = ui
            .interact(
                Rect::from_center_size(center, Vec2::splat(diameter - 2.)),
                ui.id().with("voice-orb"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(format!(
                "{status}\n{}\n{orb_label}",
                if shown.log { "Log on" } else { "Log off" }
            ));
        orb.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{orb_label}. {status}"),
            )
        });
        if orb.has_focus() || orb.hovered() {
            let amount = if orb.has_focus() { 0.9 } else { 0.4 };
            ui.painter().circle_stroke(
                center,
                radius - 2.,
                Stroke::new(1., tint.gamma_multiply(amount)),
            );
        }
        paint_wave(ui, center, shown, tint, rate, level);

        if orb.drag_started() {
            self.snapping = false;
            self.dragging = true;
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        } else if orb.clicked() && !self.only_picker {
            if self.expanded.is_none() {
                self.open_controls();
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            } else {
                self.collapse();
                if view.picker.is_some() {
                    return Some(Action::Voice(PickerAction::Cancel));
                }
            }
            ctx.request_repaint();
        }
        if self.expanded.is_none() || (PILL * diameter / ORB - surface.width()) * pixels > 3. {
            return None;
        }

        let start = surface.left()
            + if self.edge == Edge::Left {
                diameter
            } else {
                0.
            };
        let slot = (surface.width() - diameter) / 4.;
        let at = |index: f32| Pos2::new(start + slot * (index + 0.5), center.y);
        let ink = Stroke::new(1.65, Color32::WHITE);
        if !self.only_picker {
            let at_options = at(0.);
            let options = control(ui, "options", at_options, "Voice options", None);
            ui.painter()
                .line_segment([at_options - vec2(5., 0.), at_options + vec2(5., 0.)], ink);
            ui.painter()
                .line_segment([at_options - vec2(0., 5.), at_options + vec2(0., 5.)], ink);
            if options {
                self.options = !self.options;
                ui.ctx().request_repaint();
                if view.picker.is_some() {
                    return Some(Action::Voice(PickerAction::Cancel));
                }
            }

            let at_voice = at(1.);
            let choose = control(ui, "choose-voice", at_voice, "Choose voice", None);
            paint_voice_icon(ui.painter(), at_voice);
            if choose {
                self.options = false;
                return Some(if view.picker.is_some() {
                    Action::Voice(PickerAction::Cancel)
                } else {
                    Action::ChooseVoice
                });
            }

            let mic_label = if muted {
                "Unmute microphone"
            } else {
                "Mute microphone"
            };
            let red = Color32::from_rgb(205, 53, 73);
            let at_mic = at(2.);
            let mic = control(ui, "microphone", at_mic, mic_label, muted.then_some(red));
            paint_microphone(ui.painter(), at_mic, muted, red);
            if mic {
                return Some(Action::ToggleMute);
            }
        }
        let at_end = at(3.);
        let label = if self.only_picker {
            "Close voice picker"
        } else {
            "End voice conversation"
        };
        let end = control(ui, "end", at_end, label, None);
        for offset in [vec2(4.5, 4.5), vec2(4.5, -4.5)] {
            ui.painter()
                .line_segment([at_end - offset, at_end + offset], ink);
        }
        if end {
            return Some(Action::End);
        }

        if panel_height > 0.
            && ((ORB + panel_height) * diameter / ORB - surface.height()) * pixels <= 3.
        {
            let panel_y = if above {
                surface.top()
            } else {
                center.y + diameter / 2.
            };
            let panel = Rect::from_min_size(
                Pos2::new(surface.left(), panel_y),
                vec2(surface.width(), panel_height),
            );
            if self.options {
                draw_options(ui, panel, status, shown.log);
            } else if let Some(picker) = view.picker {
                return draw_picker(ui, panel, picker, shown, view.error).map(Action::Voice);
            }
        }
        None
    }
}

fn transition(ctx: &egui::Context, id: &str, active: bool) -> f32 {
    ctx.animate_bool_with_time_and_easing(
        egui::Id::new(id),
        active,
        0.22,
        egui::emath::easing::cubic_out,
    )
}

fn paint_wave(ui: &egui::Ui, center: Pos2, shown: Shown, tint: Color32, rate: f32, level: f32) {
    let time = ui.input(|i| i.time) as f32;
    let muted = shown.capture == CaptureState::Muted;
    let amplitude = if muted { 0. } else { 0.35 + 0.65 * level };
    let ink = Color32::WHITE.lerp_to_gamma(tint, if muted { 0.4 } else { 0.15 + 0.35 * level });
    for bar in -2_i32..=2 {
        let center = center + vec2(bar as f32 * 5., 0.);
        let motion = 0.72 + 0.28 * (time * (2. + rate) + bar as f32).sin();
        let height = 3. + (19. - bar.abs() as f32 * 4.) * motion * amplitude;
        ui.painter()
            .rect_filled(Rect::from_center_size(center, vec2(2.5, height)), 1.25, ink);
    }
    if shown.log {
        ui.painter().circle_filled(
            center + vec2(15., -15.),
            2.6,
            Color32::from_rgb(255, 176, 64),
        );
    }
}

fn draw_options(ui: &mut egui::Ui, panel: Rect, status: &str, log: bool) {
    let top = panel.center_top();
    ui.painter().text(
        top + vec2(0., 19.),
        egui::Align2::CENTER_CENTER,
        status,
        FontId::proportional(19.),
        Color32::WHITE,
    );
    log_badge(ui, top + vec2(0., 45.), log);
}

fn draw_picker(
    ui: &mut egui::Ui,
    panel: Rect,
    picker: &mut crate::picker::Picker,
    shown: Shown,
    error: bool,
) -> Option<PickerAction> {
    let top = panel.center_top();
    let text = |y: f32, value: &str, size: f32, color: Color32| {
        ui.painter().text(
            top + vec2(0., y),
            egui::Align2::CENTER_CENTER,
            value,
            FontId::proportional(size),
            color,
        );
    };
    let title = format!("Voice {}", picker.browsing);
    text(14., &title, 17., Color32::WHITE);
    text(
        33.,
        picker_status(picker, shown.preview, error),
        12.,
        Color32::LIGHT_GRAY,
    );
    let choices = Rect::from_min_size(panel.left_top() + vec2(0., 4.), vec2(panel.width(), 70.));
    let preview = selector(ui, choices, picker.browsing);
    let button = |label| {
        egui::Button::new(egui::RichText::new(label).size(13.).color(Color32::WHITE))
            .fill(Color32::from_white_alpha(32))
            .corner_radius(14.)
    };
    let back = ui.put(
        Rect::from_center_size(top + vec2(-47., 98.), vec2(73., 29.)),
        button("Back"),
    );
    let apply = ui.put(
        Rect::from_center_size(top + vec2(47., 98.), vec2(95., 29.)),
        button("Use voice"),
    );
    if back.clicked() {
        Some(PickerAction::Cancel)
    } else if apply.clicked() {
        Some(PickerAction::Apply)
    } else {
        preview.map(PickerAction::Preview)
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

fn orb_corner(window: Rect, edge: Edge, above: bool, diameter: f32) -> Pos2 {
    Pos2::new(
        if edge == Edge::Left {
            window.left()
        } else {
            window.right() - diameter
        },
        if above {
            window.bottom() - diameter
        } else {
            window.top()
        },
    )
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

    #[test]
    fn expanded_panels_keep_the_orb_at_the_docked_corner() {
        let panel = Rect::from_min_size(Pos2::new(100., 80.), vec2(PILL, ORB + PICKER_PANEL));
        assert_eq!(orb_corner(panel, Edge::Left, false, ORB), panel.min);
        assert_eq!(
            orb_corner(panel, Edge::Right, true, ORB),
            panel.max - Vec2::splat(ORB)
        );
    }
}
