//! A floating voice indicator shared by every CLI that uses the MCP server.

use std::{
    io::{Read, Write, stdin},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke, vec2};

use crate::{conversation::Conversation, log::log};

/// The largest size of the window. Everything in it is laid out for this size,
/// and made smaller together with the window.
const SIZE: egui::Vec2 = vec2(328., 174.);
const SMALLEST: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Activity {
    Starting = 1,
    Listening,
    Hearing,
    Working,
    Speaking,
    Muted,
    /// The agent has just been told what the user said.
    Understood,
}

/// What the floating window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub activity: Activity,
    /// The sound level, up to 31.
    pub level: u8,
    /// Whether the development log is on.
    pub log: bool,
}

impl Shown {
    fn read(input: &mut impl Read) -> Option<Self> {
        let mut bytes = [0; 2];
        input.read_exact(&mut bytes).ok()?;
        let activity = match bytes[0] & 7 {
            1 => Activity::Starting,
            2 => Activity::Listening,
            3 => Activity::Hearing,
            4 => Activity::Working,
            5 => Activity::Speaking,
            6 => Activity::Muted,
            7 => Activity::Understood,
            _ => return None,
        };
        Some(Self {
            activity,
            level: bytes[0] >> 3,
            log: bytes[1] != 0,
        })
    }

    fn bytes(self) -> [u8; 2] {
        [self.activity as u8 | (self.level << 3), self.log.into()]
    }
}

impl Activity {
    fn style(self) -> (&'static str, Color32, f32, f32) {
        let (label, rgb, pulse_rate, pulse_size) = match self {
            Self::Muted => ("Microphone muted", [255, 120, 130], 0.6, 0.4),
            Self::Starting => ("Starting microphone", [121, 163, 220], 2.8, 1.4),
            Self::Listening => ("Listening", [102, 157, 255], 2.4, 1.6),
            Self::Hearing => ("Hearing you", [94, 231, 205], 7.8, 4.1),
            Self::Understood => ("Got it", [94, 231, 205], 3.6, 2.2),
            Self::Working => ("Agent working", [171, 151, 255], 3.6, 2.2),
            Self::Speaking => ("Agent speaking", [112, 204, 255], 6.2, 3.4),
        };
        let [r, g, b] = rgb;
        (label, Color32::from_rgb(r, g, b), pulse_rate, pulse_size)
    }
}

pub(crate) fn follow(conversation: Arc<Conversation>) {
    // A headless session can explicitly opt out. Without a Linux display,
    // skip the window even when the user has enabled it.
    if std::env::var_os("CLIVOICE_OVERLAY").is_some_and(|value| value == "0")
        || (cfg!(target_os = "linux")
            && std::env::var_os("DISPLAY").is_none()
            && std::env::var_os("WAYLAND_DISPLAY").is_none())
    {
        return;
    }
    let task = thread::Builder::new()
        .name("clivoice-overlay".into())
        .spawn(move || {
            let mut previous = None;
            let mut window = None;
            while let Some(shown) = conversation.next_shown(previous) {
                window = match (previous, shown, window) {
                    (_, None, _) => None,
                    (None, Some(shown), _) => {
                        match OverlayProcess::start(shown, conversation.clone()) {
                            Ok(window) => Some(window),
                            Err(error) => {
                                log!("OVERLAY", "could not start the window: {error:#}");
                                None
                            }
                        }
                    }
                    (Some(_), Some(shown), Some(mut window)) => {
                        window.send(shown).ok().map(|()| window)
                    }
                    (Some(_), Some(_), None) => None,
                };
                previous = shown;
            }
        });
    if let Err(error) = task {
        log!("OVERLAY", "could not start the window monitor: {error}");
    }
}

/// Keep Windows from opening a black text window for a child process.
pub(crate) fn without_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

struct OverlayProcess {
    child: Child,
    input: Option<ChildStdin>,
}

impl OverlayProcess {
    fn start(shown: Shown, conversation: Arc<Conversation>) -> Result<Self> {
        // A child process gives the window its own main thread, as required
        // on macOS, and keeps renderer failures outside the voice server.
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("--voice-overlay")
            .env("CLIVOICE_MIC_CONTROL", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        without_console(&mut command);
        let mut child = command.spawn()?;
        let mut output = child
            .stdout
            .take()
            .context("missing overlay control pipe")?;
        thread::spawn(move || {
            let mut byte = [0];
            while output.read_exact(&mut byte).is_ok() {
                match byte[0] {
                    b'M' => conversation.request_mute(true),
                    b'U' => conversation.request_mute(false),
                    _ => (),
                }
            }
        });
        let input = child.stdin.take();
        let mut window = Self { child, input };
        window.send(shown)?;
        Ok(window)
    }

    fn send(&mut self, shown: Shown) -> Result<()> {
        self.input
            .as_mut()
            .context("could not open the window's input pipe")?
            .write_all(&shown.bytes())?;
        Ok(())
    }
}

impl Drop for OverlayProcess {
    fn drop(&mut self) {
        // EOF closes the window and lets it save its position. Bound the wait
        // in case a graphical driver has stalled.
        drop(self.input.take());
        let deadline = Instant::now() + Duration::from_secs(1);
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

pub(crate) fn run() -> Result<()> {
    let Some(initial) = Shown::read(&mut stdin()) else {
        return Ok(());
    };
    open(initial, false)
}

/// Only choose a voice, without a conversation.
pub(crate) fn run_picker() -> Result<()> {
    let shown = Shown {
        activity: Activity::Working,
        level: 0,
        log: false,
    };
    open(shown, true)
}

fn open(initial: Shown, only_picker: bool) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("CliVoice-Glow")
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_active(false)
            .with_taskbar(false),
        ..Default::default()
    };
    eframe::run_native(
        "CliVoice",
        options,
        Box::new(move |creation| {
            let current = Arc::new(Mutex::new(Some(initial)));
            let latest = current.clone();
            let ui = creation.egui_ctx.clone();
            thread::spawn(move || {
                // Without a conversation, nobody sends anything.
                if only_picker {
                    return;
                }
                let mut input = stdin().lock();
                loop {
                    let shown = Shown::read(&mut input);
                    *latest.lock().unwrap() = shown;
                    ui.request_repaint();
                    if shown.is_none() {
                        break;
                    }
                }
            });
            // Only the grip changes the size.
            creation
                .egui_ctx
                .options_mut(|options| options.zoom_with_keyboard = false);
            let scale = creation
                .storage
                .and_then(|storage| storage.get_string("scale")?.parse().ok())
                .map_or(1., allowed_scale);
            Ok(Box::new(Overlay {
                scale,
                last_zoom: creation.egui_ctx.zoom_factor(),
                resizing: None,
                still_since: None,
                picker: only_picker.then(crate::picker::Picker::new),
                only_picker,
                current,
                voice: crate::picker::saved().id,
                refreshed: Instant::now(),
                error: false,
            }))
        }),
    )
    .map_err(|error| anyhow!("the voice window could not open: {error}"))
}

struct Overlay {
    /// The size of the window, as a part of the largest one.
    scale: f32,
    /// The zoom of the frame before, with which egui has placed the pointer.
    last_zoom: f32,
    /// The scale and the pointer's position when the user took the grip.
    resizing: Option<(f32, egui::Vec2)>,
    /// Where the window is, and since when.
    still_since: Option<(Rect, Instant)>,
    picker: Option<crate::picker::Picker>,
    /// There is no conversation, so close when a voice has been chosen.
    only_picker: bool,
    voice: u8,
    refreshed: Instant,
    error: bool,
    current: Arc<Mutex<Option<Shown>>>,
}

impl eframe::App for Overlay {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string("scale", self.scale.to_string());
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.fit_window(ctx);
        self.stay_on_screen(ctx);
        let Some(Shown {
            activity,
            level,
            log,
        }) = *self.current.lock().unwrap()
        else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let window = ui.max_rect();
                let drag_area = Rect::from_min_max(
                    window.min + vec2(92., 0.),
                    window.right_bottom() - vec2(35.0, 58.0),
                );
                if ui
                    .interact(drag_area, ui.id().with("drag"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .drag_started()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }

                if self.refreshed.elapsed() > Duration::from_millis(250) {
                    self.voice = crate::picker::saved().id;
                    self.refreshed = Instant::now();
                    if let Some(path) = crate::picker::request_path()
                        && path.exists()
                        && std::fs::remove_file(path).is_ok()
                    {
                        self.picker.get_or_insert_with(crate::picker::Picker::new);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                let (label, color, rate, _) = activity.style();
                let size = level.max(crate::audio::output_level()) as f32 / 31.;
                if let Some(picker) = self.picker.as_mut() {
                    let id = picker.browsing;
                    let subtitle = if self.error {
                        "Could not save voice"
                    } else if activity == Activity::Muted {
                        "Microphone muted"
                    } else {
                        picker.status()
                    };
                    let title = format!("Voice {id}");
                    card(ui, window, &title, subtitle, color, rate, size);
                    if let Some(next) = selector(ui, window, id) {
                        picker.audition(next);
                    }
                    let action = |label: &str| {
                        egui::Button::new(
                            egui::RichText::new(label).size(13.).color(Color32::WHITE),
                        )
                        .fill(Color32::from_white_alpha(32))
                        .corner_radius(14.)
                    };
                    let back = ui
                        .put(
                            Rect::from_center_size(
                                window.center_top() + vec2(-53., 23.),
                                vec2(64., 28.),
                            ),
                            action("Back"),
                        )
                        .clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape));
                    let apply = ui
                        .put(
                            Rect::from_center_size(
                                window.center_top() + vec2(38., 23.),
                                vec2(98., 28.),
                            ),
                            action("Use voice"),
                        )
                        .clicked();
                    if apply {
                        self.error = crate::models::home()
                            .and_then(|home| crate::picker::save(&home, id))
                            .is_err();
                        if !self.error {
                            self.voice = id;
                        }
                    }
                    if back || (apply && !self.error) {
                        picker.stop();
                        self.picker = None;
                        self.error = false;
                        if self.only_picker {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                } else {
                    let status = if self.error {
                        "Control unavailable"
                    } else {
                        label
                    };
                    card(ui, window, status, "", color, rate, size);
                    log_badge(ui, window.center_top() + vec2(0., 23.), log);
                    if voice_button(ui, window.min + vec2(66., 26.), self.voice) {
                        self.picker = Some(crate::picker::Picker::new());
                    }
                }
                let muted = activity == Activity::Muted;
                if std::env::var_os("CLIVOICE_MIC_CONTROL").is_some() {
                    let center = window.min + vec2(27., 26.);
                    let button = ui
                        .interact(
                            Rect::from_center_size(center, vec2(40., 40.)),
                            ui.id().with("mute"),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if muted {
                            "Unmute microphone"
                        } else {
                            "Mute microphone"
                        });
                    let paint = ui.painter();
                    let bg = if muted {
                        Color32::from_rgb(205, 53, 73)
                    } else {
                        Color32::from_white_alpha(if button.hovered() { 54 } else { 27 })
                    };
                    paint.circle_filled(center, 17., bg);
                    let ink = Stroke::new(1.7_f32, Color32::WHITE);
                    paint.rect_filled(
                        Rect::from_center_size(center - vec2(0., 3.), vec2(6.5, 11.)),
                        4.,
                        Color32::WHITE,
                    );
                    let arc = (0..=16)
                        .map(|i| {
                            let angle = std::f32::consts::PI * i as f32 / 16.;
                            center + vec2(angle.cos() * 6., angle.sin() * 6. - 1.)
                        })
                        .collect();
                    paint.add(egui::Shape::line(arc, ink));
                    paint.line_segment([center + vec2(0., 5.), center + vec2(0., 8.)], ink);
                    paint.line_segment([center + vec2(-3., 8.), center + vec2(3., 8.)], ink);
                    if muted {
                        let slash = [center - vec2(8., 8.), center + vec2(8., 8.)];
                        paint.line_segment(slash, Stroke::new(4.2_f32, bg));
                        paint.line_segment(slash, ink);
                    }
                    if button.clicked() {
                        let mut out = std::io::stdout().lock();
                        if out
                            .write_all(if muted { b"U" } else { b"M" })
                            .and_then(|_| out.flush())
                            .is_err()
                        {
                            self.error = true;
                        }
                    }
                }
                self.resize_grip(ui, window);
                if muted {
                    return;
                }
                let hide =
                    Rect::from_min_size(window.right_top() + vec2(-34.0, 7.0), vec2(27.0, 27.0));
                let button = egui::Button::new(
                    egui::RichText::new("×")
                        .size(17.0)
                        .color(Color32::LIGHT_GRAY),
                )
                .frame(false);
                if ui
                    .put(hide, button)
                    .on_hover_text("Hide voice window")
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        self.last_zoom = ctx.zoom_factor();
        // Nothing moves while the microphone is muted.
        let is_still = activity == Activity::Muted && self.picker.is_none();
        let pause = if is_still { 250 } else { 33 };
        ctx.request_repaint_after(Duration::from_millis(pause));
    }
}

fn allowed_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(SMALLEST, 1.)
    } else {
        1.
    }
}

/// The scale after the pointer has moved by `moved` from where it took the grip.
fn dragged_scale(before: f32, moved: egui::Vec2) -> f32 {
    allowed_scale(before + (moved.x / SIZE.x + moved.y / SIZE.y) / 2.)
}

impl Overlay {
    /// Make the zoom and the window follow the scale. The zoom changes with the
    /// next frame, and only then does `SIZE` mean the new size.
    fn fit_window(&self, ctx: &egui::Context) {
        if ctx.zoom_factor() != self.scale {
            ctx.set_zoom_factor(self.scale);
            return;
        }
        let is_wrong = ctx.input(|i| {
            let view = i.viewport();
            view.minimized != Some(true)
                && view.inner_rect.is_some_and(|rect| {
                    // The window has whole pixels, so it may differ by one.
                    let pixels = (rect.size() - SIZE).abs() * i.pixels_per_point;
                    pixels.max_elem() > 1.5
                })
        });
        if is_wrong {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(SIZE));
        }
    }

    /// Come back if the user has left the window partly outside the screen or
    /// behind the taskbar, where they could not find it again.
    fn stay_on_screen(&mut self, ctx: &egui::Context) {
        let Some(rect) = ctx.input(|i| i.viewport().outer_rect) else {
            return;
        };
        let rect = rect * ctx.pixels_per_point();
        match self.still_since {
            // Not while they are still moving it.
            Some((before, since)) if before == rect => {
                if since.elapsed() > Duration::from_millis(600)
                    && let Some(screen) = usable_screen(rect)
                    && let Some(to) = moved_inside(rect, screen)
                {
                    self.still_since = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                        to / ctx.pixels_per_point(),
                    ));
                }
            }
            _ => self.still_since = Some((rect, Instant::now())),
        }
    }

    /// The corner by which the user makes the window smaller, or larger again.
    fn resize_grip(&mut self, ui: &mut egui::Ui, window: Rect) {
        let corner = window.right_bottom();
        let grip = ui
            .interact(
                Rect::from_min_max(corner - vec2(26., 26.), corner),
                ui.id().with("resize"),
                egui::Sense::drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeNwSe);
        let is_active = grip.hovered() || grip.dragged();
        let ink = Color32::from_white_alpha(if is_active { 230 } else { 120 });
        for length in [6., 12.] {
            ui.painter().line_segment(
                [
                    corner - vec2(10. + length, 10.),
                    corner - vec2(10., 10. + length),
                ],
                Stroke::new(1.6_f32, ink),
            );
        }
        // Changing the scale moves the pointer in egui's units although the
        // user keeps it still, so only use new positions, in the units of the
        // full size.
        let pointer = ui.input(|i| {
            i.events.iter().rev().find_map(|event| match event {
                egui::Event::PointerMoved(at) => Some(at.to_vec2() * self.last_zoom),
                _ => None,
            })
        });
        if !grip.dragged() {
            self.resizing = None;
        } else if let Some(at) = pointer {
            let (before, start) = *self.resizing.get_or_insert((self.scale, at));
            self.scale = dragged_scale(before, at - start);
        }
    }
}

/// Where a window has to go to be completely on the screen, in pixels.
fn moved_inside(window: Rect, screen: Rect) -> Option<Pos2> {
    let last = (screen.max - window.size()).max(screen.min);
    let to = window.min.clamp(screen.min, last);
    ((to - window.min).abs().max_elem() >= 1.).then_some(to)
}

/// The part of the nearest screen that the taskbar leaves free, in pixels.
#[cfg(windows)]
fn usable_screen(window: Rect) -> Option<Rect> {
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    };
    let window = RECT {
        left: window.min.x as i32,
        top: window.min.y as i32,
        right: window.max.x as i32,
        bottom: window.max.y as i32,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // Safety: both pointers are to local values, and the size is set.
    let is_known = unsafe {
        let monitor = MonitorFromRect(&window, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    };
    let free = info.rcWork;
    is_known.then(|| {
        Rect::from_min_max(
            Pos2::new(free.left as f32, free.top as f32),
            Pos2::new(free.right as f32, free.bottom as f32),
        )
    })
}

/// Other systems keep windows reachable themselves.
#[cfg(not(windows))]
fn usable_screen(_: Rect) -> Option<Rect> {
    None
}

/// The small button that opens the voice picker: a person who is speaking.
fn voice_button(ui: &mut egui::Ui, center: Pos2, voice: u8) -> bool {
    let button = ui
        .interact(
            Rect::from_center_size(center, vec2(38., 40.)),
            ui.id().with("choose-voice"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("Choose voice. Now: voice {voice}"));
    let paint = ui.painter();
    let light = if button.hovered() { 54 } else { 27 };
    paint.circle_filled(center, 17., Color32::from_white_alpha(light));
    let ink = Stroke::new(1.7_f32, Color32::WHITE);
    let arc = |middle: Pos2, radius: f32, from: f32, to: f32| {
        let points = (0..=12)
            .map(|i| {
                let angle = (from + (to - from) * i as f32 / 12.).to_radians();
                middle + vec2(angle.cos(), angle.sin()) * radius
            })
            .collect();
        paint.add(egui::Shape::line(points, ink));
    };
    let head = center + vec2(-3., -3.5);
    paint.circle_stroke(head, 3.2, ink);
    arc(center + vec2(-3., 7.5), 5.8, 180., 360.);
    arc(head, 7.2, -35., 35.);
    arc(head, 10.8, -38., 38.);
    button.clicked()
}

/// Whether what the user says is being saved for development.
fn log_badge(ui: &mut egui::Ui, center: Pos2, is_on: bool) {
    let (label, dot, ink, explanation) = if is_on {
        (
            "Log on",
            Color32::from_rgb(255, 176, 64),
            Color32::WHITE,
            "What you say is saved as text on this computer.\nSay \"turn the log off\" to stop.",
        )
    } else {
        (
            "Log off",
            Color32::from_white_alpha(90),
            Color32::from_white_alpha(150),
            "Nothing you say is saved.\nSay \"log\" to save it as text, to find problems.",
        )
    };
    let rect = Rect::from_center_size(center, vec2(76., 22.));
    // It only answers to hovering, so the window can still be dragged by it.
    ui.interact(rect, ui.id().with("log"), egui::Sense::hover())
        .on_hover_text(explanation);
    let paint = ui.painter();
    paint.rect_filled(rect, 11., Color32::from_black_alpha(116));
    paint.circle_filled(rect.left_center() + vec2(14., 0.), 3.5, dot);
    paint.text(
        rect.left_center() + vec2(24., 0.),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.),
        ink,
    );
}

/// A continuous light field under the controls. The lower corners follow
/// circular arcs so the glow stays inside the transparent floating window.
pub(crate) fn card(
    ui: &mut egui::Ui,
    rect: Rect,
    title: &str,
    detail: &str,
    tint: Color32,
    rate: f32,
    intensity: f32,
) {
    let dt = ui.input(|i| i.stable_dt.min(0.08));
    let intensity = ui.ctx().data_mut(|d| {
        let value = d.get_temp_mut_or_default::<f32>(ui.id().with("envelope"));
        let tau = if intensity > *value { 0.035 } else { 0.15 };
        *value += (intensity - *value) * (1. - (-dt / tau).exp());
        *value
    });
    let key = ui.id().with("light phase");
    let t = ui.ctx().data_mut(|d| {
        let phase = d.get_temp_mut_or_default::<f32>(key);
        *phase += dt * (2. + rate) * intensity;
        *phase
    });
    let p = ui.painter().clone();
    let mut mesh = egui::Mesh::default();
    let radius = rect.height() * 0.16;
    const X: u32 = 52;
    const Y: u32 = 40;
    for j in 0..=Y {
        let y = j as f32 / Y as f32;
        let edge = (radius - y.min(1. - y) * rect.height()).max(0.);
        let inset = radius - (radius * radius - edge * edge).max(0.).sqrt();
        for i in 0..=X {
            let x = i as f32 / X as f32;
            let a = 0.5 + 0.5 * (x * 9. + t).sin();
            let b = 0.5 + 0.5 * (x * 14. - t * 1.4).cos();
            let spread = 0.125 + 0.046 * a + 0.036 * b + intensity * (0.17 + 0.22 * a + 0.08 * b);
            let glow = (-((1. - y) / spread).powi(2)).exp();
            let haze = y.powi(2) * (0.72 + 0.28 * b);
            let cyan = (-((x - 0.48 - 0.14 * t.sin()) * 5.).powi(2)).exp();
            let violet = x.powi(3);
            let channel = |base: f32, ambient: f32, light: f32, accent: u8| {
                (base
                    + ambient * haze
                    + glow
                        * (0.68 + 0.65 * intensity)
                        * (light * (0.76 + 0.24 * b) + accent as f32 * 0.09)) as u8
            };
            let c = Color32::from_rgb(
                channel(17., 17. + 24. * violet, 41. + 101. * violet, tint.r()),
                channel(18., 38., 80. + 57. * cyan - 24. * violet, tint.g()),
                channel(22., 65., 148. + 16. * a, tint.b()),
            );
            mesh.colored_vertex(
                rect.min + vec2(inset + x * (rect.width() - 2. * inset), y * rect.height()),
                c,
            );
            if i < X && j < Y {
                let n = j * (X + 1) + i;
                mesh.add_triangle(n, n + 1, n + X + 1);
                mesh.add_triangle(n + 1, n + X + 2, n + X + 1);
            }
        }
    }
    p.add(mesh);
    let at = |x: f32, y: f32| rect.min + vec2(x * rect.width(), y * rect.height());
    let white = Color32::WHITE;
    // A title alone is in the middle, and may be a longer text.
    let (y, size) = if detail.is_empty() {
        (0.48, 0.145)
    } else {
        (0.36, 0.163)
    };
    p.text(
        at(0.5, y),
        egui::Align2::CENTER_CENTER,
        title,
        FontId::proportional(rect.height() * size),
        white,
    );
    p.text(
        at(0.5, 0.56),
        egui::Align2::CENTER_CENTER,
        detail,
        FontId::proportional(15.),
        Color32::from_rgb(224, 238, 255),
    );
}

pub(crate) fn selector(ui: &mut egui::Ui, rect: Rect, id: u8) -> Option<u8> {
    let p = ui.painter().clone();
    let white = Color32::WHITE;
    let at = |x: f32, y: f32| rect.min + vec2(x * rect.width(), y * rect.height());
    let mut next = None;
    for (dir, label) in [(-1.0, "Previous voice"), (1.0, "Next voice")] {
        let center = at(0.5 + dir * 0.405, 0.805);
        let r = ui
            .interact(
                Rect::from_center_size(center, vec2(42., 42.)),
                ui.id().with(label),
                egui::Sense::click(),
            )
            .on_hover_text(label)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.hovered() {
            p.circle_filled(center, 17., Color32::from_white_alpha(32));
        }
        for dy in [-5., 5.] {
            p.line_segment(
                [center + vec2(-dir * 2., dy), center + vec2(dir * 3., 0.)],
                Stroke::new(2.6_f32, white),
            );
        }
        if r.clicked() {
            next = Some((id + if dir > 0. { 1 } else { 9 }) % 10);
        }
    }
    let mut x = rect.center().x - 77.;
    for n in 0..10 {
        let w = if n == id { 28. } else { 14. };
        let center = Pos2::new(x + w / 2., at(0., 0.805).y);
        let r = ui
            .interact(
                Rect::from_center_size(center, vec2(w, 30.)),
                ui.id().with(("voice", n)),
                egui::Sense::click(),
            )
            .on_hover_text(format!("Voice {n}"))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.clicked() {
            next = Some(n);
        }
        if n == id {
            p.rect_filled(Rect::from_center_size(center, vec2(22., 7.)), 4., white);
        } else {
            p.circle_filled(
                center,
                if r.hovered() { 4. } else { 2.8 },
                Color32::from_white_alpha(185),
            );
        }
        x += w;
    }
    ui.ctx().request_repaint_after(Duration::from_millis(33));
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_only_gets_smaller_than_its_full_size() {
        assert_eq!(dragged_scale(1., vec2(50., 50.)), 1.);
        assert_eq!(dragged_scale(1., SIZE * -0.25), 0.75);
        assert_eq!(dragged_scale(0.75, SIZE * 0.25), 1.);
        assert_eq!(dragged_scale(1., SIZE * -0.9), SMALLEST);
        assert_eq!(allowed_scale(f32::NAN), 1.);
    }

    /// Plays the part of the real window: pixels, and what egui asks of them.
    fn drag_grip(overlay: &mut Overlay, window: &mut egui::Vec2, screen: f32, path: &[egui::Vec2]) {
        let ctx = egui::Context::default();
        let button = |at: egui::Vec2, pressed, points: f32| egui::Event::PointerButton {
            pos: (at / points).to_pos2(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let last = path.len() - 1;
        // Some frames without the pointer moving, before, between and after.
        for step in 0..(path.len() + 2) * 4 {
            // Positions are in points of the zoom before this frame.
            let points = ctx.zoom_factor() * screen;
            let mut events = Vec::new();
            if step % 4 == 0 && step >= 4 && step / 4 - 1 <= last {
                let index = step / 4 - 1;
                let at = path[index];
                events.push(egui::Event::PointerMoved((at / points).to_pos2()));
                if index == 0 {
                    events.push(button(at, true, points));
                }
            }
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, *window / points)),
                events,
                ..Default::default()
            };
            let view = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            view.native_pixels_per_point = Some(screen);
            view.inner_rect = input.screen_rect;
            let output = ctx.run(input, |ctx| {
                overlay.fit_window(ctx);
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| overlay.resize_grip(ui, ui.max_rect()));
                overlay.last_zoom = ctx.zoom_factor();
            });
            for command in &output.viewport_output[&egui::ViewportId::ROOT].commands {
                if let egui::ViewportCommand::InnerSize(size) = command {
                    *window = (*size * ctx.pixels_per_point()).round();
                }
            }
        }
    }

    #[test]
    fn the_grip_follows_the_pointer() {
        for screen in [1., 1.5] {
            let full = SIZE * screen;
            let inside = vec2(9., 9.);
            let mut overlay = Overlay {
                scale: 1.,
                last_zoom: 1.,
                resizing: None,
                still_since: None,
                picker: None,
                only_picker: false,
                voice: 0,
                refreshed: Instant::now(),
                error: false,
                current: Arc::default(),
            };
            let mut window = full;
            let path: Vec<_> = [1., 0.95, 0.9, 0.8, 0.7]
                .map(|part| full * part - inside)
                .into();
            drag_grip(&mut overlay, &mut window, screen, &path);
            assert!((overlay.scale - 0.7).abs() < 0.01, "{}", overlay.scale);
            assert!((window - full * 0.7).abs().max_elem() < 2., "{window}");
            // And back, further than allowed.
            let path: Vec<_> = [0.7, 0.8, 1.3].map(|part| full * part - inside).into();
            drag_grip(&mut overlay, &mut window, screen, &path);
            assert_eq!(overlay.scale, 1.);
            assert_eq!(window, full);
        }
    }

    #[test]
    fn the_person_opens_the_voice_picker() {
        let ctx = egui::Context::default();
        let center = Pos2::new(66., 26.);
        let button = |pressed| egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut clicks = 0;
        for events in [
            vec![],
            vec![egui::Event::PointerMoved(center)],
            vec![button(true)],
            vec![button(false)],
            vec![],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| clicks += u32::from(voice_button(ui, center, 7)));
            });
        }
        assert_eq!(clicks, 1);
    }

    #[test]
    fn a_window_behind_the_taskbar_comes_back() {
        let screen = Rect::from_min_max(Pos2::ZERO, Pos2::new(1920., 1032.));
        let at = |x, y| Rect::from_min_size(Pos2::new(x, y), SIZE);
        let to = |x, y| Some(Pos2::new(x, y));
        assert_eq!(moved_inside(at(197., 1048.), screen), to(197., 858.));
        assert_eq!(moved_inside(at(-50., 1900.), screen), to(0., 858.));
        assert_eq!(moved_inside(at(1592., 858.), screen), None);
    }

    #[test]
    fn the_window_receives_what_was_sent() {
        for activity in [
            Activity::Starting,
            Activity::Listening,
            Activity::Hearing,
            Activity::Working,
            Activity::Speaking,
            Activity::Muted,
            Activity::Understood,
        ] {
            for (level, log) in [(0, true), (31, false), (31, true)] {
                let shown = Shown {
                    activity,
                    level,
                    log,
                };
                assert_eq!(Shown::read(&mut &shown.bytes()[..]), Some(shown));
            }
        }
        assert_eq!(Shown::read(&mut &[][..]), None);
    }
}
