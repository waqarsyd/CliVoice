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

use crate::{
    conversation::{CaptureState, Conversation},
    log::log,
    models,
};

#[cfg(windows)]
mod compact;

/// The largest size of the window. Everything in it is laid out for this size,
/// and made smaller together with the window.
#[cfg(not(windows))]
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
#[repr(u8)]
pub(crate) enum PreviewStatus {
    Idle,
    Queued,
    Playing,
    Unavailable,
}

enum PickerAction {
    Preview(u8),
    Apply,
    Cancel,
}

fn picker_status(picker: &mut crate::picker::Picker, preview: PreviewStatus, error: bool) -> &str {
    if error {
        return "Could not save voice";
    }
    match preview {
        PreviewStatus::Queued => "Preview queued",
        PreviewStatus::Playing => "Playing preview",
        PreviewStatus::Unavailable => "Preview unavailable",
        PreviewStatus::Idle => picker.status(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub activity: Activity,
    /// The sound level, up to 31.
    pub level: u8,
    /// Whether the development log is on.
    pub log: bool,
    /// Whether speaker output is muted.
    pub speaker_muted: bool,
    pub capture: CaptureState,
    pub preview: PreviewStatus,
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
            log: bytes[1] & 1 != 0,
            speaker_muted: bytes[1] & (1 << 6) != 0,
            capture: if bytes[1] & (1 << 7) != 0 {
                CaptureState::Sleeping
            } else {
                CaptureState::from_byte((bytes[1] >> 3) & 7)
            },
            preview: match (bytes[1] >> 1) & 3 {
                1 => PreviewStatus::Queued,
                2 => PreviewStatus::Playing,
                3 => PreviewStatus::Unavailable,
                _ => PreviewStatus::Idle,
            },
        })
    }

    fn bytes(self) -> [u8; 2] {
        let (capture_bits, sleeping_bit) = if self.capture == CaptureState::Sleeping {
            (0_u8, 1_u8 << 7)
        } else {
            (self.capture as u8, 0_u8)
        };
        [
            self.activity as u8 | (self.level << 3),
            u8::from(self.log)
                | (self.preview as u8) << 1
                | capture_bits << 3
                | u8::from(self.speaker_muted) << 6
                | sleeping_bit,
        ]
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
            let mut window: Option<OverlayProcess> = None;
            while let Some(frame) = conversation.next_shown(previous) {
                match frame {
                    None => window = None,
                    Some((session, shown)) => {
                        if previous.is_some_and(|(old, _)| old != session) {
                            window = None;
                        }
                        if let Some(child) = &mut window
                            && (!matches!(child.child.try_wait(), Ok(None))
                                || previous != frame && child.send(shown).is_err())
                        {
                            conversation.end_from_window(session);
                            window = None;
                            previous = frame;
                            continue;
                        }
                        if window.is_none() {
                            match OverlayProcess::start(session, shown, conversation.clone()) {
                                Ok(next) => window = next,
                                Err(error) => {
                                    log!("OVERLAY", "could not start the window: {error:#}")
                                }
                            }
                        }
                    }
                }
                previous = frame;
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
    _lease: std::fs::File,
}

impl OverlayProcess {
    fn start(session: u64, shown: Shown, conversation: Arc<Conversation>) -> Result<Option<Self>> {
        let Some(lease) = window_lease()? else {
            std::fs::write(handoff_path()?, b"")?;
            return Ok(None);
        };
        let _ = std::fs::remove_file(handoff_path()?);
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
                    b'M' => conversation.request_mute(session, true),
                    b'U' => conversation.request_mute(session, false),
                    b'S' => conversation.request_speaker_mute(session, true),
                    b'L' => conversation.request_speaker_mute(session, false),
                    b'E' => {
                        conversation.end_from_window(session);
                        break;
                    }
                    b'P' => conversation.request_preview(session, None),
                    b'0'..=b'9' => conversation.request_preview(session, Some(byte[0] - b'0')),
                    _ => (),
                }
            }
        });
        let input = child.stdin.take();
        let mut window = Self {
            child,
            input,
            _lease: lease,
        };
        window.send(shown)?;
        Ok(Some(window))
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
    let Some(_lease) = window_lease()? else {
        std::fs::write(crate::picker::request_path()?, b"show")?;
        return Ok(());
    };
    // This process owns the window. Discard a previous handoff left by a
    // conversation that ended before it could claim it.
    let _ = std::fs::remove_file(handoff_path()?);
    let shown = Shown {
        activity: Activity::Working,
        level: 0,
        log: false,
        speaker_muted: false,
        capture: CaptureState::Closed,
        preview: PreviewStatus::Idle,
    };
    open(shown, true)
}

pub(crate) fn window_lease() -> Result<Option<std::fs::File>> {
    models::try_lock(&models::home()?.join("voice-window.lock"))
}

fn handoff_path() -> Result<std::path::PathBuf> {
    Ok(models::home()?.join("voice-window-handoff"))
}

fn open(initial: Shown, only_picker: bool) -> Result<()> {
    #[cfg(windows)]
    let initial_size = egui::Vec2::splat(compact::ORB);
    #[cfg(not(windows))]
    let initial_size = SIZE;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("CliVoice-Glow")
            .with_inner_size(initial_size)
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_active(only_picker)
            .with_taskbar(false),
        persist_window: !cfg!(windows),
        persistence_path: std::env::var_os("CLIVOICE_DATA_DIR")
            .and_then(|_| models::home().ok())
            .map(|home| home.join("overlay.ron")),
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
            #[cfg(not(windows))]
            let scale = creation
                .storage
                .and_then(|storage| storage.get_string("scale")?.parse().ok())
                .map_or(1., allowed_scale);
            Ok(Box::new(Overlay {
                #[cfg(not(windows))]
                scale,
                #[cfg(not(windows))]
                last_zoom: creation.egui_ctx.zoom_factor(),
                #[cfg(not(windows))]
                resizing: None,
                #[cfg(not(windows))]
                still_since: None,
                picker: only_picker.then(|| crate::picker::Picker::new(true)),
                only_picker,
                current,
                voice: crate::picker::saved().id,
                refreshed: Instant::now(),
                error: false,
                #[cfg(windows)]
                compact: compact::Compact::new(creation.storage, only_picker),
            }))
        }),
    )
    .map_err(|error| anyhow!("the voice window could not open: {error}"))
}

struct Overlay {
    /// The size of the window, as a part of the largest one.
    #[cfg(not(windows))]
    scale: f32,
    /// The zoom of the frame before, with which egui has placed the pointer.
    #[cfg(not(windows))]
    last_zoom: f32,
    /// The scale and the pointer's position when the user took the grip.
    #[cfg(not(windows))]
    resizing: Option<ResizeDrag>,
    /// Where the window is, and since when.
    #[cfg(not(windows))]
    still_since: Option<(Rect, Instant)>,
    picker: Option<crate::picker::Picker>,
    /// There is no conversation, so close when a voice has been chosen.
    only_picker: bool,
    voice: u8,
    refreshed: Instant,
    error: bool,
    #[cfg(windows)]
    compact: compact::Compact,
    current: Arc<Mutex<Option<Shown>>>,
}

impl eframe::App for Overlay {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        #[cfg(not(windows))]
        storage.set_string("scale", self.scale.to_string());
        #[cfg(windows)]
        self.compact.save(storage);
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let Some(shown) = *self.current.lock().unwrap() else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested {
            self.close(ctx);
            return;
        }
        self.refresh(ctx);
        #[cfg(windows)]
        self.show_compact(ctx, shown);
        #[cfg(not(windows))]
        self.show_card(ctx, shown);
    }
}

impl Overlay {
    #[cfg(windows)]
    fn show_compact(&mut self, ctx: &egui::Context, shown: Shown) {
        let view = compact::View {
            shown,
            picker: self.picker.as_mut(),
            error: self.error,
        };
        match self.compact.show(ctx, view) {
            Some(compact::Action::ChooseVoice) => {
                self.picker = Some(crate::picker::Picker::new(self.only_picker));
            }
            Some(compact::Action::Voice(choice)) => self.pick_voice(ctx, choice),
            Some(compact::Action::ToggleMute) => {
                let closed_or_muted = matches!(
                    shown.capture,
                    CaptureState::Muting | CaptureState::Muted | CaptureState::Sleeping
                );
                self.send_control(if closed_or_muted { b'U' } else { b'M' });
            }
            Some(compact::Action::ToggleSpeaker) => {
                self.send_control(if shown.speaker_muted { b'L' } else { b'S' });
            }
            Some(compact::Action::End) => self.close(ctx),
            None => {}
        }
    }

    #[cfg(not(windows))]
    fn show_card(&mut self, ctx: &egui::Context, shown: Shown) {
        let Shown {
            activity,
            level,
            log,
            capture,
            preview,
            ..
        } = shown;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let window = Rect::from_min_size(ui.max_rect().min, SIZE);
                let drag_area = Rect::from_min_max(
                    window.min + vec2(92., 0.),
                    window.right_bottom() - vec2(35., 58.),
                );
                if ui
                    .interact(drag_area, ui.id().with("drag"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .drag_started()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }

                let (label, color, rate, _) = activity.style();
                let size = level.max(crate::audio::output_level()) as f32 / 31.;
                if let Some(picker) = self.picker.as_mut() {
                    let id = picker.browsing;
                    let subtitle = picker_status(picker, preview, self.error);
                    let title = format!("Voice {id}");
                    card(ui, window, &title, subtitle, color, rate, size);
                    let audition = selector(ui, window, id);
                    let action = |label: &str| {
                        egui::Button::new(
                            egui::RichText::new(label)
                                .size(13_f32.max(9. / ctx.zoom_factor()))
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_white_alpha(32))
                        .corner_radius(14.)
                    };
                    let back = ui
                        .put(
                            Rect::from_center_size(window.min + vec2(85., 24.), vec2(64., 36.)),
                            action("Back"),
                        )
                        .clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape));
                    let apply = ui
                        .put(
                            Rect::from_center_size(window.min + vec2(167., 24.), vec2(96., 36.)),
                            action("Use voice"),
                        )
                        .clicked();
                    if back {
                        self.pick_voice(ctx, PickerAction::Cancel);
                    } else if apply {
                        self.pick_voice(ctx, PickerAction::Apply);
                    } else if let Some(next) = audition {
                        self.pick_voice(ctx, PickerAction::Preview(next));
                    }
                    if !self.only_picker {
                        log_badge(ui, window.min + vec2(254., 23.), log);
                    }
                } else {
                    let status = if self.error {
                        "Control unavailable"
                    } else {
                        match capture {
                            CaptureState::Muting => "Muting microphone",
                            CaptureState::Opening => "Starting microphone",
                            CaptureState::Closing => "Closing microphone",
                            CaptureState::Sleeping => "Working · mic off",
                            _ => label,
                        }
                    };
                    card(ui, window, status, "", color, rate, size);
                    log_badge(ui, window.center_top() + vec2(0., 23.), log);
                    let spacing = 16. * (1. - self.scale);
                    if voice_button(ui, window.min + vec2(66. + spacing, 26.), self.voice) {
                        self.picker = Some(crate::picker::Picker::new(false));
                    }
                }
                let muted = capture == CaptureState::Muted;
                if !self.only_picker && std::env::var_os("CLIVOICE_MIC_CONTROL").is_some() {
                    let center = window.min + vec2(27., 26.);
                    let label = if muted {
                        "Unmute microphone"
                    } else if capture == CaptureState::Sleeping {
                        "Resume microphone"
                    } else if capture == CaptureState::PreviewPaused {
                        "Mute microphone · currently paused for preview"
                    } else {
                        "Mute microphone"
                    };
                    let button = ui
                        .interact(
                            Rect::from_center_size(
                                center,
                                vec2(38. + 12. * (1. - self.scale), 48.),
                            ),
                            ui.id().with("mute"),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(label);
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label)
                    });
                    let paint = ui.painter();
                    let bg = if muted {
                        Color32::from_rgb(205, 53, 73)
                    } else {
                        Color32::from_white_alpha(if button.hovered() { 54 } else { 27 })
                    };
                    paint.circle_filled(center, 17., bg);
                    paint_microphone(paint, center, muted, bg);
                    if button.clicked() {
                        self.send_control(if muted { b'U' } else { b'M' });
                    }
                }
                self.resize_grip(ui, window);
                let close_area =
                    Rect::from_center_size(window.right_top() + vec2(-19., 24.), vec2(36., 46.));
                let close_label = if self.only_picker {
                    "Close voice picker"
                } else {
                    "End voice conversation"
                };
                let close = ui
                    .interact(close_area, ui.id().with("close"), egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(close_label);
                close.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, close_label)
                });
                ui.painter().text(
                    close_area.center(),
                    egui::Align2::CENTER_CENTER,
                    "×",
                    FontId::proportional(21.),
                    Color32::LIGHT_GRAY,
                );
                if close.clicked() {
                    self.close(ctx);
                }
            });
        self.fit_window(ctx);
        self.stay_on_screen(ctx);
        self.last_zoom = ctx.zoom_factor();
        // Nothing moves while the microphone is muted.
        let is_still = activity == Activity::Muted && self.picker.is_none();
        let pause = if is_still { 250 } else { 33 };
        ctx.request_repaint_after(Duration::from_millis(pause));
    }
}

#[cfg(not(windows))]
fn allowed_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(SMALLEST, 1.)
    } else {
        1.
    }
}

#[cfg(not(windows))]
struct ResizeDrag {
    scale: f32,
    start: egui::Vec2,
    horizontal: Option<bool>,
}

#[cfg(not(windows))]
impl ResizeDrag {
    fn scale_at(&mut self, pointer: egui::Vec2) -> f32 {
        let travel = pointer - self.start;
        if self.horizontal.is_none() && travel.abs().max_elem() < 2. {
            return self.scale;
        }
        let movement = travel / SIZE;
        let horizontal = *self
            .horizontal
            .get_or_insert(movement.x.abs() >= movement.y.abs());
        allowed_scale(self.scale + if horizontal { movement.x } else { movement.y })
    }
}

impl Overlay {
    fn refresh(&mut self, ctx: &egui::Context) {
        if self.refreshed.elapsed() <= Duration::from_millis(250) {
            return;
        }
        self.voice = crate::picker::saved().id;
        self.refreshed = Instant::now();
        if self.only_picker && handoff_path().is_ok_and(|path| path.exists()) {
            if let Some(picker) = &mut self.picker {
                picker.stop();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if crate::picker::request_path().is_ok_and(|path| std::fs::remove_file(path).is_ok()) {
            self.picker
                .get_or_insert_with(|| crate::picker::Picker::new(self.only_picker));
            #[cfg(windows)]
            self.compact.open_controls();
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn pick_voice(&mut self, ctx: &egui::Context, action: PickerAction) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        if let PickerAction::Preview(next) = action {
            picker.audition(next);
            if !self.only_picker {
                self.send_control(b'0' + next);
            }
            return;
        }
        if let PickerAction::Apply = action {
            self.error = models::home()
                .and_then(|home| crate::picker::save(&home, picker.browsing))
                .is_err();
            if self.error {
                return;
            }
            self.voice = picker.browsing;
        }
        picker.stop();
        self.picker = None;
        self.error = false;
        if self.only_picker {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            self.send_control(b'P');
        }
    }

    fn send_control(&mut self, command: u8) {
        let mut out = std::io::stdout().lock();
        self.error = out.write_all(&[command]).and_then(|_| out.flush()).is_err();
    }

    fn close(&mut self, ctx: &egui::Context) {
        if self.only_picker {
            if let Some(picker) = &mut self.picker {
                picker.stop();
            }
        } else {
            self.send_control(b'E');
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Viewport commands use the current frame's zoom, including when a new
    /// zoom will take effect on the next frame.
    #[cfg(not(windows))]
    fn fit_window(&self, ctx: &egui::Context) {
        let zoom = ctx.zoom_factor();
        if zoom != self.scale {
            ctx.set_zoom_factor(self.scale);
        }
        let size = SIZE * (self.scale / zoom);
        let is_wrong = ctx.input(|i| {
            let view = i.viewport();
            view.minimized != Some(true)
                && view.inner_rect.is_some_and(|rect| {
                    // The window has whole pixels, so it may differ by one.
                    let pixels = (rect.size() - size).abs() * i.pixels_per_point;
                    pixels.max_elem() > 1.5
                })
        });
        if is_wrong {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
    }

    /// Come back if the user has left the window partly outside the screen or
    /// behind the taskbar, where they could not find it again.
    #[cfg(not(windows))]
    fn stay_on_screen(&mut self, ctx: &egui::Context) {
        if self.resizing.is_some() || ctx.input(|i| i.pointer.primary_down()) {
            self.still_since = None;
            return;
        }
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
    #[cfg(not(windows))]
    fn resize_grip(&mut self, ui: &mut egui::Ui, window: Rect) {
        let corner = window.right_bottom();
        let grip = ui
            .interact(
                Rect::from_min_max(corner - vec2(39., 38.), corner),
                ui.id().with("resize"),
                egui::Sense::drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeNwSe)
            .on_hover_text("Resize window · right-click for size controls");
        grip.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Window size")
        });
        if grip.has_focus() {
            let increment = ui.input(|i| {
                i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp)
            });
            let decrement = ui.input(|i| {
                i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown)
            });
            self.scale = allowed_scale(
                self.scale + 0.05 * (i8::from(increment) - i8::from(decrement)) as f32,
            );
        }
        grip.context_menu(|ui| {
            ui.label("Window size");
            ui.add(egui::Slider::new(&mut self.scale, SMALLEST..=1.).fixed_decimals(2));
        });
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
        if grip.drag_started() {
            grip.request_focus();
            if let Some(start) = ui.input(|i| i.pointer.press_origin()) {
                self.resizing = Some(ResizeDrag {
                    scale: self.scale,
                    start: start.to_vec2() * self.last_zoom,
                    horizontal: None,
                });
            }
        }
        if (grip.dragged() || grip.drag_stopped())
            && let (Some(drag), Some(at)) = (&mut self.resizing, pointer)
        {
            self.scale = drag.scale_at(at);
        }
        if !grip.dragged() {
            self.resizing = None;
        }
    }
}

#[cfg(windows)]
const VOICE_INK: Color32 = Color32::from_rgb(27, 48, 76);
#[cfg(not(windows))]
const VOICE_INK: Color32 = Color32::WHITE;

fn paint_microphone(paint: &egui::Painter, center: Pos2, muted: bool, background: Color32) {
    let color = if muted { Color32::WHITE } else { VOICE_INK };
    let ink = Stroke::new(1.7, color);
    paint.rect_filled(
        Rect::from_center_size(center - vec2(0., 3.), vec2(6.5, 11.)),
        4.,
        color,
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
        paint.line_segment(slash, Stroke::new(4.2, background));
        paint.line_segment(slash, ink);
    }
}

#[cfg(windows)]
fn paint_speaker(
    paint: &egui::Painter,
    center: Pos2,
    muted: bool,
    background: Color32,
    scale: f32,
) {
    let color = if muted { Color32::WHITE } else { VOICE_INK };
    let ink = Stroke::new(1.65 * scale, color);
    let body = vec![
        center + vec2(-6.8, -2.8) * scale,
        center + vec2(-3.2, -2.8) * scale,
        center + vec2(1.4, -6.5) * scale,
        center + vec2(1.4, 6.5) * scale,
        center + vec2(-3.2, 2.8) * scale,
        center + vec2(-6.8, 2.8) * scale,
    ];
    paint.add(egui::Shape::convex_polygon(body, color, Stroke::NONE));
    if muted {
        let slash = [
            center + vec2(-7.5, -7.5) * scale,
            center + vec2(7.5, 7.5) * scale,
        ];
        paint.line_segment(slash, Stroke::new(3.8 * scale, background));
        paint.line_segment(slash, ink);
    } else {
        for r in [4.2_f32, 7.2] {
            let arc = (0..=10)
                .map(|i| {
                    let angle = -0.95 + 1.9 * i as f32 / 10.;
                    center + vec2(1.2 + angle.cos() * r, angle.sin() * r) * scale
                })
                .collect();
            paint.add(egui::Shape::line(arc, Stroke::new(1.45 * scale, color)));
        }
    }
}

/// Where a window has to go to be completely on the screen, in pixels.
#[cfg(not(windows))]
fn moved_inside(window: Rect, screen: Rect) -> Option<Pos2> {
    let last = (screen.max - window.size()).max(screen.min);
    let to = window.min.clamp(screen.min, last);
    ((to - window.min).abs().max_elem() >= 1.).then_some(to)
}

/// Other systems keep windows reachable themselves.
#[cfg(not(windows))]
fn usable_screen(_: Rect) -> Option<Rect> {
    None
}

/// The small button that opens the voice picker: a person who is speaking.
#[cfg(not(windows))]
fn voice_button(ui: &mut egui::Ui, center: Pos2, voice: u8) -> bool {
    let zoom = ui.ctx().zoom_factor().max(SMALLEST);
    let button = ui
        .interact(
            Rect::from_center_size(center, vec2(38_f32.max(23. / zoom), 48.)),
            ui.id().with("choose-voice"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("Choose voice. Now: voice {voice}"));
    button
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Choose voice"));
    let paint = ui.painter();
    let light = if button.hovered() { 54 } else { 27 };
    paint.circle_filled(center, 17., Color32::from_white_alpha(light));
    paint_voice_icon(paint, center);
    button.clicked()
}

fn paint_voice_icon(paint: &egui::Painter, center: Pos2) {
    let ink = Stroke::new(1.7_f32, VOICE_INK);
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
            "The CliVoice development log is off.\nSay \"log\" to save diagnostics as text. Your coding agent manages its own transcripts.",
        )
    };
    let zoom = ui.ctx().zoom_factor().max(SMALLEST);
    let rect = Rect::from_center_size(center, vec2(76., 22_f32.max(14. / zoom)));
    // It only answers to hovering, so the window can still be dragged by it.
    ui.interact(rect, ui.id().with("log"), egui::Sense::hover())
        .on_hover_text(explanation);
    let paint = ui.painter();
    let (background, dot, ink) = if cfg!(windows) {
        let marker = if is_on {
            dot
        } else {
            Color32::from_rgb(112, 135, 165)
        };
        (Color32::from_white_alpha(200), marker, VOICE_INK)
    } else {
        (Color32::from_black_alpha(116), dot, ink)
    };
    paint.rect_filled(rect, 11., background);
    paint.circle_filled(rect.left_center() + vec2(10., 0.), 3.5, dot);
    paint.text(
        rect.left_center() + vec2(18., 0.),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12_f32.max(9. / zoom)),
        ink,
    );
}

/// A continuous light field under the controls. The lower corners follow
/// circular arcs so the glow stays inside the transparent floating window.
#[cfg(not(windows))]
fn paint_light_field(
    ui: &egui::Ui,
    rect: Rect,
    (accent, rate, intensity): (Color32, f32, f32),
    radius: f32,
    [columns, rows]: [u32; 2],
    opacity: u8,
) {
    let dt = ui.input(|i| i.stable_dt.min(0.08));
    let intensity = ui.ctx().data_mut(|d| {
        let value = d.get_temp_mut_or_default::<f32>(ui.id().with("envelope"));
        let (rise, fall) = if cfg!(windows) {
            (0.095, 0.29)
        } else {
            (0.035, 0.15)
        };
        let tau = if intensity > *value { rise } else { fall };
        *value += (intensity - *value) * (1. - (-dt / tau).exp());
        *value
    });
    let key = ui.id().with("light phase");
    let t = ui.ctx().data_mut(|d| {
        let phase = d.get_temp_mut_or_default::<f32>(key);
        let speed = if cfg!(windows) {
            0.85 + 0.12 * rate
        } else {
            2. + rate
        };
        *phase += dt * speed * intensity;
        *phase
    });
    let mut mesh = egui::Mesh::default();
    for j in 0..=rows {
        let y = j as f32 / rows as f32;
        let edge = (radius - y.min(1. - y) * rect.height()).max(0.);
        let inset = radius - (radius * radius - edge * edge).max(0.).sqrt();
        for i in 0..=columns {
            let x = i as f32 / columns as f32;
            let across = inset + x * (rect.width() - 2. * inset);
            let color = if cfg!(windows) {
                // Sample the color in window coordinates. A normalized mesh row
                // narrows at a rounded edge and would pinch the colors together.
                let x = across / rect.width().max(1.);
                let drift = (x * std::f32::consts::TAU - t).sin();
                let crest = 0.76 - intensity * (0.23 + 0.065 * drift);
                let depth = ((y - crest + 0.20) / 0.42).clamp(0., 1.);
                let cloud = depth * depth * (3. - 2. * depth);
                let sky = Color32::from_rgb(65, 144, 231)
                    .lerp_to_gamma(Color32::from_rgb(137, 204, 249), 0.42 + 0.14 * drift);
                Color32::from_rgb(248, 252, 255)
                    .lerp_to_gamma(sky, cloud * (0.79 + 0.21 * intensity))
            } else {
                let a = 0.5 + 0.5 * (x * 9. + t).sin();
                let b = 0.5 + 0.5 * (x * 14. - t * 1.4).cos();
                let spread =
                    0.125 + 0.046 * a + 0.036 * b + intensity * (0.17 + 0.22 * a + 0.08 * b);
                let glow = (-((1. - y) / spread).powi(2)).exp();
                let haze = y.powi(2) * (0.72 + 0.28 * b);
                let cyan = (-((x - 0.48 - 0.14 * t.sin()) * 5.).powi(2)).exp();
                let violet = x.powi(3);
                let channel = |base: f32, ambient: f32, light: f32, tint: u8| {
                    (base
                        + ambient * haze
                        + glow
                            * (0.68 + 0.65 * intensity)
                            * (light * (0.76 + 0.24 * b) + tint as f32 * 0.09))
                        as u8
                };
                Color32::from_rgb(
                    channel(17., 17. + 24. * violet, 41. + 101. * violet, accent.r()),
                    channel(18., 38., 80. + 57. * cyan - 24. * violet, accent.g()),
                    channel(22., 65., 148. + 16. * a, accent.b()),
                )
            };
            let c = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), opacity);
            mesh.colored_vertex(rect.min + vec2(across, y * rect.height()), c);
            if i < columns && j < rows {
                let n = j * (columns + 1) + i;
                mesh.add_triangle(n, n + 1, n + columns + 1);
                mesh.add_triangle(n + 1, n + columns + 2, n + columns + 1);
            }
        }
    }
    ui.painter().add(mesh);
}

#[cfg(not(windows))]
fn card(
    ui: &mut egui::Ui,
    rect: Rect,
    title: &str,
    detail: &str,
    tint: Color32,
    rate: f32,
    intensity: f32,
) {
    paint_light_field(
        ui,
        rect,
        (tint, rate, intensity),
        rect.height() * 0.16,
        [52, 40],
        255,
    );
    let p = ui.painter();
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
        FontId::proportional(15_f32.max(9. / ui.ctx().zoom_factor())),
        Color32::from_rgb(224, 238, 255),
    );
}

pub(crate) fn selector(ui: &mut egui::Ui, rect: Rect, id: u8) -> Option<u8> {
    let horizontal_scale = (rect.width() / 328.).min(1.);
    let p = ui.painter().clone();
    let ink = VOICE_INK;
    let at = |x: f32, y: f32| rect.min + vec2(x * rect.width(), y * rect.height());
    let mut next = None;
    for (dir, label) in [(-1.0, "Previous voice"), (1.0, "Next voice")] {
        let center = at(0.5 + dir * 0.31, 0.805);
        let r = ui
            .interact(
                Rect::from_center_size(center, vec2(42. * horizontal_scale, 42.)),
                ui.id().with(label),
                egui::Sense::click(),
            )
            .on_hover_text(label)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.hovered() {
            p.circle_filled(center, 17., ink.gamma_multiply(0.13));
        }
        for dy in [-5., 5.] {
            p.line_segment(
                [center + vec2(-dir * 2., dy), center + vec2(dir * 3., 0.)],
                Stroke::new(2.6_f32, ink),
            );
        }
        if r.clicked() {
            next = Some((id + if dir > 0. { 1 } else { 9 }) % 10);
        }
    }
    let mut x = rect.center().x - 77. * horizontal_scale;
    for n in 0..10 {
        let w = if n == id { 28. } else { 14. } * horizontal_scale;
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
            p.rect_filled(
                Rect::from_center_size(center, vec2(22. * horizontal_scale, 7.)),
                4.,
                ink,
            );
        } else {
            p.circle_filled(
                center,
                if r.hovered() { 4. } else { 2.8 },
                ink.gamma_multiply(0.73),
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
    #[cfg(not(windows))]
    fn the_window_only_gets_smaller_than_its_full_size() {
        let mut drag = ResizeDrag {
            scale: 1.,
            start: egui::Vec2::ZERO,
            horizontal: None,
        };
        assert_eq!(drag.scale_at(vec2(50., 50.)), 1.);
        assert_eq!(drag.scale_at(SIZE * -0.25), 0.75);
        assert_eq!(drag.scale_at(SIZE * -0.9), SMALLEST);
        assert_eq!(allowed_scale(f32::NAN), 1.);
    }

    /// Plays the part of the real window: pixels, and what egui asks of them.
    #[cfg(not(windows))]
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
            if step == (last + 2) * 4 {
                events.push(button(path[last], false, points));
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
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        overlay.resize_grip(ui, Rect::from_min_size(ui.max_rect().min, SIZE))
                    });
                overlay.fit_window(ctx);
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
    #[cfg(not(windows))]
    fn the_grip_follows_the_pointer() {
        for screen in [1., 1.25, 1.5, 2.] {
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
            assert_eq!(window, full.round());
            for travel in [vec2(-full.x / 4., 0.), vec2(0., -full.y / 4.)] {
                let start = full - inside;
                // One movement event is sufficient on either axis.
                drag_grip(&mut overlay, &mut window, screen, &[start, start + travel]);
                assert!((overlay.scale - 0.75).abs() < 0.01, "{}", overlay.scale);
                assert!((window - full * 0.75).abs().max_elem() < 2., "{window}");
                let start = window - inside;
                drag_grip(&mut overlay, &mut window, screen, &[start, start - travel]);
            }
        }
    }

    #[test]
    #[cfg(not(windows))]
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
    #[cfg(not(windows))]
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
                for speaker_muted in [false, true] {
                    let shown = Shown {
                        activity,
                        level,
                        log,
                        speaker_muted,
                        capture: CaptureState::Open,
                        preview: PreviewStatus::Playing,
                    };
                    assert_eq!(Shown::read(&mut &shown.bytes()[..]), Some(shown));
                }
            }
        }
        assert_eq!(Shown::read(&mut &[][..]), None);
        let sleeping = Shown {
            activity: Activity::Working,
            level: 0,
            log: true,
            speaker_muted: false,
            capture: CaptureState::Sleeping,
            preview: PreviewStatus::Idle,
        };
        assert_eq!(Shown::read(&mut &sleeping.bytes()[..]), Some(sleeping));
    }
}
