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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Activity {
    Starting = 1,
    Listening,
    Hearing,
    Working,
    Speaking,
}

impl Activity {
    fn read(input: &mut impl Read) -> Option<Self> {
        let mut byte = [0];
        input.read_exact(&mut byte).ok()?;
        match byte[0] {
            1 => Some(Self::Starting),
            2 => Some(Self::Listening),
            3 => Some(Self::Hearing),
            4 => Some(Self::Working),
            5 => Some(Self::Speaking),
            _ => None,
        }
    }

    fn style(self) -> (&'static str, Color32, f32, f32) {
        let (label, rgb, pulse_rate, pulse_size) = match self {
            Self::Starting => ("Starting microphone", [121, 163, 220], 2.8, 1.4),
            Self::Listening => ("Listening", [102, 157, 255], 2.4, 1.6),
            Self::Hearing => ("Hearing you", [94, 231, 205], 7.8, 4.1),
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
            while let Some(activity) = conversation.next_activity(previous) {
                window = match (previous, activity, window) {
                    (_, None, _) => None,
                    (None, Some(activity), _) => match OverlayProcess::start(activity) {
                        Ok(window) => Some(window),
                        Err(error) => {
                            log!("OVERLAY", "could not start the window: {error:#}");
                            None
                        }
                    },
                    (Some(_), Some(activity), Some(mut window)) => {
                        window.send(activity).ok().map(|()| window)
                    }
                    (Some(_), Some(_), None) => None,
                };
                previous = activity;
            }
        });
    if let Err(error) = task {
        log!("OVERLAY", "could not start the window monitor: {error}");
    }
}

struct OverlayProcess {
    child: Child,
    input: Option<ChildStdin>,
}

impl OverlayProcess {
    fn start(activity: Activity) -> Result<Self> {
        // A child process gives the window its own main thread, as required
        // on macOS, and keeps renderer failures outside the voice server.
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("--voice-overlay")
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let input = child.stdin.take();
        let mut window = Self { child, input };
        window.send(activity)?;
        Ok(window)
    }

    fn send(&mut self, activity: Activity) -> Result<()> {
        self.input
            .as_mut()
            .context("could not open the window's input pipe")?
            .write_all(&[activity as u8])?;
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
    let Some(initial) = Activity::read(&mut stdin()) else {
        return Ok(());
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("CliVoice")
            .with_inner_size([262.0, 86.0])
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
                let mut input = stdin().lock();
                loop {
                    let activity = Activity::read(&mut input);
                    *latest.lock().unwrap() = activity;
                    ui.request_repaint();
                    if activity.is_none() {
                        break;
                    }
                }
            });
            Ok(Box::new(Overlay { current }))
        }),
    )
    .map_err(|error| anyhow!("the voice window could not open: {error}"))
}

struct Overlay {
    current: Arc<Mutex<Option<Activity>>>,
}

impl eframe::App for Overlay {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let Some(activity) = *self.current.lock().unwrap() else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let window = ui.max_rect();
                let drag_area =
                    Rect::from_min_max(window.min, window.right_bottom() - vec2(35.0, 0.0));
                if ui
                    .interact(drag_area, ui.id().with("drag"), egui::Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .drag_started()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }

                let (label, color, rate, size) = activity.style();
                let time = ui.input(|input| input.time) as f32;
                let surface = window.shrink(1.0);
                let paint = ui.painter();
                paint.rect_filled(surface, 18.0, Color32::from_rgb(12, 17, 29));
                paint.rect_stroke(
                    surface,
                    18.0,
                    Stroke::new(1.0, Color32::from_rgb(49, 64, 89)),
                    egui::StrokeKind::Inside,
                );
                orb(
                    paint,
                    window.left_top() + vec2(43.0, 43.0),
                    color,
                    time * rate,
                    size,
                );
                paint.text(
                    window.left_top() + vec2(82.0, 32.0),
                    egui::Align2::LEFT_CENTER,
                    "CliVoice",
                    FontId::proportional(12.0),
                    Color32::from_rgb(160, 173, 196),
                );
                paint.text(
                    window.left_top() + vec2(82.0, 53.0),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(16.0),
                    Color32::from_rgb(237, 244, 255),
                );

                let hide =
                    Rect::from_min_size(window.right_top() + vec2(-34.0, 7.0), vec2(27.0, 27.0));
                let button = egui::Button::new(egui::RichText::new("×").size(17.0)).frame(false);
                if ui
                    .put(hide, button)
                    .on_hover_text("Hide voice window")
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

fn orb(paint: &egui::Painter, center: Pos2, color: Color32, phase: f32, pulse_size: f32) {
    let pulse = (phase.sin() + 1.0) * 0.5;
    let radius = 15.0 + pulse * pulse_size;
    for ring in (1..=8).rev() {
        let spread = ring as f32 * 2.0;
        paint.circle_filled(center, radius + spread, color.gamma_multiply(0.023));
    }
    paint.circle_stroke(
        center,
        radius + 7.0,
        Stroke::new(1.0, color.gamma_multiply(0.18 + 0.18 * pulse)),
    );
    paint.circle_filled(center, radius, Color32::from_rgb(22, 43, 93));
    let light = center - vec2(radius * 0.28, radius * 0.31);
    for step in (1..=14).rev() {
        let scale = step as f32 / 14.0;
        let tint = color.lerp_to_gamma(Color32::WHITE, 0.72 * (1.0 - scale));
        paint.circle_filled(
            light.lerp(center, scale * 0.33),
            radius * scale * 0.87,
            tint,
        );
    }
}
