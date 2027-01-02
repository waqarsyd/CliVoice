//! The floating voice window on Windows.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, FontId, Pos2, Rect, Stroke, TextureHandle, TextureOptions, Vec2,
    ViewportCommand, vec2,
};
use windows::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
};

use super::{
    Activity, CaptureState, PickerAction, Shown, VOICE_INK, log_badge, paint_microphone,
    paint_speaker, paint_voice_icon, picker_status, selector,
};

pub(super) const ORB: f32 = 60.;
const CONTROL_GAP: f32 = 8.;
const CONTROLS: f32 = 232.;
const PILL: f32 = ORB + CONTROL_GAP + CONTROLS;
const STATUS_PANEL: f32 = 62.;
const PICKER_PANEL: f32 = 123.;
const EDGE_INSET: f32 = 12.;
const FRAME: Duration = Duration::from_millis(16);
const MUTE_COLOR: Color32 = Color32::from_rgb(193, 33, 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Edge {
    Left,
    #[default]
    Right,
}

#[derive(Clone, Copy)]
struct OrbCorner {
    edge: Edge,
    above: bool,
}

pub(super) enum Action {
    ChooseVoice,
    Voice(PickerAction),
    ToggleMute,
    ToggleSpeaker,
    End,
}

pub(super) struct View<'a> {
    pub(super) shown: Shown,
    pub(super) picker: Option<&'a mut crate::picker::Picker>,
    pub(super) error: bool,
}

/// Cached per-pixel anti-aliased rounded surface for smooth, borderless edges.
#[derive(Default)]
struct OrbSurface {
    texture: Option<TextureHandle>,
    key: Option<([usize; 2], u32, u32, i32)>,
}

impl OrbSurface {
    fn paint(&mut self, ui: &egui::Ui, rect: Rect, radius: f32, rate: f32, target: f32) {
        let pixels = ui.ctx().pixels_per_point();
        let dt = ui.input(|i| i.stable_dt.min(0.08));
        let intensity = ui.ctx().data_mut(|d| {
            let value = d.get_temp_mut_or_default::<f32>(ui.id().with("envelope"));
            let tau = if target > *value { 0.095 } else { 0.29 };
            *value += (target - *value) * (1. - (-dt / tau).exp());
            if (*value - target).abs() < 0.002 && target == 0. {
                *value = 0.;
            }
            *value
        });
        let phase = ui.ctx().data_mut(|d| {
            let p = d.get_temp_mut_or_default::<f32>(ui.id().with("light phase"));
            if intensity > 0. {
                *p += dt * (0.85 + 0.12 * rate) * intensity;
                *p = p.rem_euclid(std::f32::consts::TAU);
            }
            *p
        });
        let w = (rect.width() * pixels).round().max(2.) as usize;
        let h = (rect.height() * pixels).round().max(2.) as usize;
        let key = (
            [w, h],
            (radius * pixels * 4.).round() as u32,
            (intensity * 255.).round() as u32,
            (phase * 64.).round() as i32,
        );
        if self.key != Some(key) || self.texture.is_none() {
            let image = render_orb_surface(w, h, radius * pixels, intensity, phase);
            let options = TextureOptions::LINEAR;
            match &mut self.texture {
                Some(handle) => handle.set(image, options),
                None => {
                    self.texture = Some(ui.ctx().load_texture("orb-surface", image, options));
                }
            }
            self.key = Some(key);
        }
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                Color32::WHITE,
            );
        }
    }
}

fn render_orb_surface(
    w: usize,
    h: usize,
    radius_px: f32,
    intensity: f32,
    phase: f32,
) -> ColorImage {
    let margin = 1.25_f32;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let half_w = (cx - margin).max(0.5);
    let half_h = (cy - margin).max(0.5);
    let r = (radius_px - margin).clamp(0., half_w.min(half_h));
    let hx = (half_w - r).max(0.);
    let hy = (half_h - r).max(0.);
    let inv_w = 1. / w as f32;
    let inv_h = 1. / h as f32;
    let base_alpha = 0.945_f32;
    let cloud_strength = 0.79 + 0.21 * intensity;
    let columns: Vec<_> = (0..w)
        .map(|ix| {
            let px = ix as f32 + 0.5;
            let dx = (px - cx).abs() - hx;
            let drift = (px * inv_w * std::f32::consts::TAU - phase).sin();
            let crest = 0.74 - intensity * (0.24 + 0.065 * drift);
            let sky_t = 0.42 + 0.14 * drift;
            (dx, dx.max(0.).powi(2), crest, sky_t)
        })
        .collect();

    let mut pixels = vec![Color32::TRANSPARENT; w * h];
    for iy in 0..h {
        let py = iy as f32 + 0.5;
        let y = py * inv_h;
        let dy = (py - cy).abs() - hy;
        let dy_pos = dy.max(0.);
        let top_factor = (1. - y).clamp(0., 1.);
        let sheen_y = top_factor * top_factor;
        let row = iy * w;

        for (ix, &(dx, dx_squared, crest, sky_t)) in columns.iter().enumerate() {
            let dist = (dx_squared + dy_pos * dy_pos).sqrt() + dx.max(dy).min(0.) - r;
            let coverage = (0.5 - dist).clamp(0., 1.);
            if coverage <= 0. {
                continue;
            }
            let depth = ((y - crest + 0.22) / 0.44).clamp(0., 1.);
            let cloud = depth * depth * (3. - 2. * depth) * cloud_strength;

            // Soft sky-to-azure lower cloud over a pale frosted upper surface.
            let sr = 62. + (139. - 62.) * sky_t;
            let sg = 141. + (206. - 141.) * sky_t;
            let sb = 232. + (250. - 232.) * sky_t;
            let mut cr = 248. + (sr - 248.) * cloud;
            let mut cg = 252. + (sg - 252.) * cloud;
            let mut cb = 255. + (sb - 255.) * cloud;

            // Delicate inner top highlight for a finished glass edge without a border.
            let rim = (-((dist + 1.1).max(0.)) / 4.2).exp() * sheen_y * 0.28;
            cr += (255. - cr) * rim;
            cg += (255. - cg) * rim;
            cb += (255. - cb) * rim;

            let a = coverage * base_alpha;
            pixels[row + ix] = Color32::from_rgba_premultiplied(
                (cr * a).round() as u8,
                (cg * a).round() as u8,
                (cb * a).round() as u8,
                (a * 255.).round() as u8,
            );
        }
    }
    ColorImage {
        size: [w, h],
        source_size: vec2(w as f32, h as f32),
        pixels,
    }
}

pub(super) struct Compact {
    /// The orb's position in desktop pixels, independent of its open panels.
    position: Option<Pos2>,
    edge: Edge,
    expanded: Option<Instant>,
    options: bool,
    drag: Option<OrbCorner>,
    snapping: bool,
    only_picker: bool,
    surface: OrbSurface,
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
            drag: None,
            snapping: false,
            only_picker,
            surface: OrbSurface::default(),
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

    fn expanded_width(&self) -> f32 {
        if self.only_picker {
            ORB + CONTROLS
        } else {
            PILL
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, view: View<'_>) -> Option<Action> {
        self.show_on_desktop(ctx, view, work_area_at)
    }

    fn show_on_desktop(
        &mut self,
        ctx: &egui::Context,
        view: View<'_>,
        work_area: impl FnOnce(Pos2) -> Option<Rect>,
    ) -> Option<Action> {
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
        let screen = work_area(initial + Vec2::splat(orb_size / 2.))?;
        let (edge, docked) = dock(initial, screen, orb_size, EDGE_INSET * native);
        if self.drag.is_none() {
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
        let size = vec2(
            egui::lerp(ORB..=self.expanded_width(), horizontal),
            ORB + vertical,
        ) * native;
        let above = docked.y + (ORB + panel.max(vertical)) * native > screen.bottom();
        let corner = self.drag.unwrap_or(OrbCorner {
            edge: self.edge,
            above,
        });
        let shown = view.shown;
        let action = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.draw(ui, view, size, panel, corner))
            .inner;

        if let Some(corner) = self.drag {
            if ctx.input(|i| i.pointer.primary_down()) {
                ctx.request_repaint_after(FRAME);
                return action;
            }
            self.drag = None;
            self.snapping = true;
            // Preserve the corner the user grabbed even if the window's DPI changed.
            let measured = orb_size.min(current.width()).min(current.height());
            let center = orb_corner(current, corner.edge, corner.above, measured)
                + Vec2::splat(measured / 2.);
            self.position = Some(center - Vec2::splat(orb_size / 2.));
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
        let active =
            shown.level > 0 || matches!(shown.activity, Activity::Hearing | Activity::Speaking);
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
        corner: OrbCorner,
    ) -> Option<Action> {
        let OrbCorner { edge, above } = corner;
        let ctx = ui.ctx().clone();
        let pixels = ctx.pixels_per_point();
        let available = ui.max_rect();
        let size = (size / pixels).min(available.size());
        let native = ctx.native_pixels_per_point().unwrap_or(1.);
        let diameter = ORB * native / pixels;
        let origin = orb_corner(available, edge, above, 0.)
            - vec2(
                if edge == Edge::Right { size.x } else { 0. },
                if above { size.y } else { 0. },
            );
        let surface = Rect::from_min_size(origin, size);
        let orb_size = diameter.min(size.x).min(size.y);
        let orb = Rect::from_min_size(
            orb_corner(surface, edge, above, orb_size),
            Vec2::splat(orb_size),
        );
        let center = orb.center();
        let shown = view.shown;
        let muted = matches!(shown.capture, CaptureState::Muting | CaptureState::Muted);
        let speaker_muted = shown.speaker_muted;
        let (status, _, rate, _) = if muted {
            Activity::Muted
        } else {
            shown.activity
        }
        .style();
        let status = if shown.capture == CaptureState::Muting {
            shown.capture.message()
        } else if view.error && view.picker.is_none() {
            "Control unavailable"
        } else {
            status
        };
        let level = match shown.activity {
            Activity::Hearing if !muted => shown.level,
            Activity::Speaking | Activity::Muted if !speaker_muted => shown.level,
            _ => 0,
        };
        let controls = controls_rect(
            surface,
            edge,
            orb_size,
            if self.only_picker {
                0.
            } else {
                CONTROL_GAP * native / pixels
            },
        );
        let glow = if self.only_picker { surface } else { orb };
        self.surface
            .paint(ui, glow, orb_size / 2., rate, f32::from(level) / 31.);
        if !self.only_picker && controls.width() > 0. {
            ui.painter().rect_filled(
                controls,
                (orb_size / 2.).min(controls.width() / 2.),
                Color32::from_rgba_unmultiplied(226, 237, 250, 244),
            );
        }

        let orb_label = if self.expanded.is_some() {
            "Collapse voice controls"
        } else {
            "Open voice controls"
        };
        let speaker_note = if speaker_muted { "\nSpeaker muted" } else { "" };
        let orb_button = ui
            .interact(
                orb.shrink(1.),
                ui.id().with("voice-orb"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(format!(
                "{status}{speaker_note}\n{}\n{orb_label}",
                if shown.log { "Log on" } else { "Log off" }
            ));
        orb_button.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{orb_label}. {status}{speaker_note}"),
            )
        });
        if muted && speaker_muted {
            ui.painter().circle_filled(center, 14.5, MUTE_COLOR);
            paint_microphone(ui.painter(), center, true, MUTE_COLOR);
            let badge = center + vec2(15., 13.);
            ui.painter().circle_filled(badge, 9.5, MUTE_COLOR);
            paint_speaker(ui.painter(), badge, true, MUTE_COLOR, 0.58);
        } else if muted {
            ui.painter().circle_filled(center, 15., MUTE_COLOR);
            paint_microphone(ui.painter(), center, true, MUTE_COLOR);
        } else if speaker_muted {
            ui.painter().circle_filled(center, 15., MUTE_COLOR);
            paint_speaker(ui.painter(), center, true, MUTE_COLOR, 1.);
        }
        if shown.log {
            ui.painter().circle_filled(
                center + vec2(15., -15.),
                2.6,
                Color32::from_rgb(255, 176, 64),
            );
        }

        if orb_button.drag_started() {
            self.snapping = false;
            self.drag = Some(corner);
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        } else if orb_button.clicked() && !self.only_picker {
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
        if self.expanded.is_none()
            || (self.expanded_width() * diameter / ORB - surface.width()) * pixels > 3.
        {
            return None;
        }

        let slot = controls.width() / 5.;
        let at = |index: f32| Pos2::new(controls.left() + slot * (index + 0.5), center.y);
        let ink = Stroke::new(1.65, VOICE_INK);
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

            let speaker_label = if speaker_muted {
                "Unmute speaker"
            } else {
                "Mute speaker"
            };
            let at_speaker = at(2.);
            let speaker = control(
                ui,
                "speaker",
                at_speaker,
                speaker_label,
                speaker_muted.then_some(MUTE_COLOR),
            );
            paint_speaker(ui.painter(), at_speaker, speaker_muted, MUTE_COLOR, 1.);
            if speaker {
                return Some(Action::ToggleSpeaker);
            }

            let mic_label = if muted {
                "Unmute microphone"
            } else {
                "Mute microphone"
            };
            let at_mic = at(3.);
            let mic = control(
                ui,
                "microphone",
                at_mic,
                mic_label,
                muted.then_some(MUTE_COLOR),
            );
            paint_microphone(ui.painter(), at_mic, muted, MUTE_COLOR);
            if mic {
                return Some(Action::ToggleMute);
            }
        }
        let at_end = at(4.);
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
            let panel_top = if above { controls.top() } else { orb.bottom() };
            let panel_rect = if self.only_picker { surface } else { controls };
            let panel = Rect::from_min_size(
                Pos2::new(panel_rect.left(), panel_top),
                vec2(panel_rect.width(), panel_height),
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

fn draw_options(ui: &mut egui::Ui, panel: Rect, status: &str, log: bool) {
    let top = panel.center_top();
    ui.painter().text(
        top + vec2(0., 19.),
        egui::Align2::CENTER_CENTER,
        status,
        FontId::proportional(19.),
        VOICE_INK,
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
    text(14., &title, 17., VOICE_INK);
    text(
        33.,
        picker_status(picker, shown.preview, error),
        12.,
        Color32::from_rgb(56, 79, 107),
    );
    let choices = Rect::from_min_size(panel.left_top() + vec2(0., 4.), vec2(panel.width(), 70.));
    let preview = selector(ui, choices, picker.browsing);
    let button = |label| {
        egui::Button::new(egui::RichText::new(label).size(13.).color(VOICE_INK))
            .fill(Color32::from_white_alpha(200))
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
    let background = color.unwrap_or_else(|| {
        Color32::from_white_alpha(if button.hovered() || button.has_focus() {
            255
        } else {
            205
        })
    });
    ui.painter().circle_filled(center, 18., background);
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

fn controls_rect(mut window: Rect, edge: Edge, orb_size: f32, gap: f32) -> Rect {
    let inset = (orb_size + gap).min(window.width());
    match edge {
        Edge::Left => window.min.x += inset,
        Edge::Right => window.max.x -= inset,
    }
    window
}

fn work_area_at(center: Pos2) -> Option<Rect> {
    let point = POINT {
        x: center.x.floor() as i32,
        y: center.y.floor() as i32,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // Safety: the point is in desktop pixels, and info is a live, sized output.
    let found = unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    };
    found.then(|| {
        Rect::from_min_max(
            Pos2::new(info.rcWork.left as f32, info.rcWork.top as f32),
            Pos2::new(info.rcWork.right as f32, info.rcWork.bottom as f32),
        )
    })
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
        let left_controls = controls_rect(panel, Edge::Left, ORB, CONTROL_GAP);
        assert_eq!(left_controls.min.x, panel.min.x + ORB + CONTROL_GAP);
        assert_eq!(left_controls.width(), CONTROLS);
        let right_controls = controls_rect(panel, Edge::Right, ORB, CONTROL_GAP);
        assert_eq!(right_controls.max.x, panel.max.x - ORB - CONTROL_GAP);
        assert_eq!(right_controls.width(), CONTROLS);
        let collapsed = Rect::from_min_size(panel.min, Vec2::splat(ORB));
        assert_eq!(
            controls_rect(collapsed, Edge::Left, ORB, CONTROL_GAP).width(),
            0.
        );
    }

    #[test]
    fn drag_between_mixed_dpi_displays_uses_the_destination_work_area() {
        let primary = Rect::from_min_max(Pos2::ZERO, Pos2::new(1920., 1040.));
        let secondary = Rect::from_min_max(Pos2::new(-1440., -240.), Pos2::new(0., 690.));
        let ctx = egui::Context::default();
        let mut orb = Compact::new(None, false);
        let mut time = 0.;
        let size = vec2(PILL, ORB + STATUS_PANEL);
        let mut window = Rect::from_min_size(Pos2::new(1908. - PILL, 850.), size);

        // The right-hand orb was in the top row when Windows started the drag.
        // The DPI changed mid-drag, and the old dock would now put it at the bottom.
        orb.position = Some(Pos2::new(1848., 850.));
        orb.open_controls();
        orb.options = true;
        let mut frame =
            |orb: &mut Compact, window: &mut Rect, scale: f32, secondary_connected: bool| {
                time += 1. / 60.;
                let mut input = egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window.size() / scale)),
                    ..Default::default()
                };
                let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
                viewport.outer_rect = Some(*window / scale);
                viewport.native_pixels_per_point = Some(scale);
                viewport.focused = Some(true);
                let result = ctx.run(input, |ctx| {
                    orb.show_on_desktop(
                        ctx,
                        View {
                            shown: Shown {
                                activity: Activity::Listening,
                                level: 0,
                                log: false,
                                speaker_muted: false,
                                capture: CaptureState::Open,
                                preview: super::super::PreviewStatus::Idle,
                            },
                            picker: None,
                            error: false,
                        },
                        |point| {
                            Some(if secondary_connected && point.x < 0. {
                                secondary
                            } else {
                                primary
                            })
                        },
                    );
                });
                for command in &result.viewport_output[&egui::ViewportId::ROOT].commands {
                    match command {
                        ViewportCommand::InnerSize(size) => {
                            *window = Rect::from_min_size(window.min, (*size * scale).round())
                        }
                        ViewportCommand::OuterPosition(min) => {
                            *window = Rect::from_min_size((*min * scale).round(), window.size())
                        }
                        _ => (),
                    }
                }
            };

        frame(&mut orb, &mut window, 1., true);
        assert_eq!(window.size(), size);
        orb.drag = Some(OrbCorner {
            edge: Edge::Right,
            above: false,
        });
        let grabbed_orb = Pos2::new(-47., -170.);
        window = Rect::from_min_size(grabbed_orb - vec2((PILL - ORB) * 1.5, 0.), size * 1.5);
        frame(&mut orb, &mut window, 1.5, true);
        assert!(orb.drag.is_none());
        assert_eq!(orb.position, Some(grabbed_orb));
        for _ in 0..35 {
            frame(&mut orb, &mut window, 1.5, true);
        }
        assert_eq!(window.size(), vec2((PILL * 1.5).round(), 183.));
        assert!((window.max.x + 18.).abs() <= 1.);
        assert!((window.min.y + 170.).abs() <= 1.);

        orb.collapse();
        for _ in 0..30 {
            frame(&mut orb, &mut window, 1.5, true);
        }
        assert!((window.size() - Vec2::splat(90.)).abs().max_elem() <= 1.);
        assert!((window.max.x + 18.).abs() <= 1.);

        let saved = orb.position;
        orb.drag = Some(OrbCorner {
            edge: Edge::Right,
            above: false,
        });
        window = Rect::from_min_size(Pos2::new(-21., 400.), Vec2::splat(75.));
        for _ in 0..35 {
            frame(&mut orb, &mut window, 1.25, true);
        }
        assert_eq!(window.size(), Vec2::splat(75.));
        assert!((window.min.x - 15.).abs() <= 1.);

        // The same saved location must be recovered onto the remaining monitor.
        orb.position = saved;
        frame(&mut orb, &mut window, 1.25, false);
        assert_eq!(window.size(), Vec2::splat(75.));
        assert_eq!(window.min, Pos2::new(15., 15.));
    }

    #[test]
    fn orb_surface_has_smooth_transparent_corners_and_opaque_center() {
        let image = render_orb_surface(90, 90, 45., 0., 0.);
        // Outside corners are completely transparent.
        assert_eq!(image.pixels[0].a(), 0);
        assert_eq!(image.pixels[89].a(), 0);
        // Center is filled cleanly.
        assert!(image.pixels[45 * 90 + 45].a() > 235);
        // Top-edge anti-aliased transition contains partial alpha values (no jagged step).
        let top_alphas: Vec<u8> = (0..90).map(|x| image.pixels[10 * 90 + x].a()).collect();
        assert!(top_alphas.iter().any(|&a| a > 0 && a < 235));
    }
}
