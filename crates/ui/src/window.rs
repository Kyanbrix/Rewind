//! The real window, and a way to draw the same picture into a file.

use crate::{
    icon::{self, Kind},
    look,
    raster::{Raster, Target},
    view::App,
};
use egui::{FullOutput, RawInput, Rect, ViewportId, epaint::ClippedShape, pos2, vec2};
use softbuffer::{Context, Surface};
use std::{
    error::Error,
    num::NonZeroU32,
    sync::Arc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::{Icon, Window, WindowId},
};

const SIZE: (f64, f64) = (880.0, 580.0);
const SMALLEST: (f64, f64) = (780.0, 420.0);

/// Something that happens outside the window.
enum Outside {
    /// The app has something new to draw.
    Wake,
    /// A screen reader starts, stops or presses a button.
    #[cfg(windows)]
    Reader(egui_winit::accesskit_winit::Event),
}

#[cfg(windows)]
impl From<egui_winit::accesskit_winit::Event> for Outside {
    fn from(event: egui_winit::accesskit_winit::Event) -> Self {
        Self::Reader(event)
    }
}

/// Makes the app once there is a way to wake the window from another thread.
type Build = Box<dyn FnOnce(Arc<dyn Fn() + Send + Sync>) -> App>;

pub fn run(title: String, build: Build) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::<Outside>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let wake = proxy.clone();
    let app = build(Arc::new(move || {
        let _ = wake.send_event(Outside::Wake);
    }));
    let mut handler = Handler {
        title,
        app,
        proxy,
        shown: None,
        error: None,
    };
    event_loop.run_app(&mut handler)?;
    handler.error.map_or(Ok(()), Err)
}

struct Handler {
    title: String,
    app: App,
    /// Only screen readers need it, and they are supported on Windows only.
    #[cfg_attr(not(windows), allow(dead_code))]
    proxy: EventLoopProxy<Outside>,
    shown: Option<Shown>,
    error: Option<Box<dyn Error>>,
}

struct Shown {
    window: Arc<Window>,
    surface: Surface<Arc<Window>, Arc<Window>>,
    egui: egui_winit::State,
    raster: Raster,
    /// What is on the screen now, to paint it again and to see whether anything has changed.
    shapes: Vec<ClippedShape>,
    size: PhysicalSize<u32>,
    updated: Instant,
    update_at: Option<Instant>,
}

/// No faster than this, whatever happens.
const FRAME: Duration = Duration::from_millis(16);
/// Moving the mouse only changes the color of a button.
const MOUSE_FRAME: Duration = Duration::from_millis(33);

impl Shown {
    fn open(event_loop: &ActiveEventLoop, title: &str) -> Result<Self, Box<dyn Error>> {
        // At 150 % on a small screen the usual size does not fit.
        let room = event_loop
            .primary_monitor()
            .or_else(|| event_loop.available_monitors().next())
            .map(|m| m.size().to_logical::<f64>(m.scale_factor()));
        let (width, height) = room.map_or(SIZE, |room| {
            (
                SIZE.0.min(room.width - 20.0).max(SMALLEST.0),
                SIZE.1.min(room.height - 90.0).max(SMALLEST.1),
            )
        });
        const ICON: u32 = 64;
        let attributes = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(LogicalSize::new(SMALLEST.0, SMALLEST.1))
            .with_window_icon(Icon::from_rgba(icon::rgba(Kind::Program, ICON), ICON, ICON).ok())
            // Shown after the first picture is ready, so it never flashes empty.
            .with_visible(false);
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::WindowAttributesExtWindows;
            attributes.with_class_name(crate::win::WINDOW_CLASS)
        };
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = Surface::new(&Context::new(window.clone())?, window.clone())?;
        let context = egui::Context::default();
        look::style(&context);
        let egui =
            egui_winit::State::new(context, ViewportId::ROOT, &window, None, None, Some(4096));
        Ok(Self {
            window,
            surface,
            egui,
            raster: Raster::default(),
            shapes: Vec::new(),
            size: PhysicalSize::default(),
            updated: Instant::now(),
            update_at: None,
        })
    }

    /// Asks for an update, at least `gap` after the last one.
    fn update_soon(&mut self, gap: Duration) {
        let at = self.updated + gap;
        self.update_at = Some(self.update_at.map_or(at, |planned| planned.min(at)));
    }

    /// Runs the app and paints the window if something looks different now.
    fn update(&mut self, app: &mut App) -> Result<(), Box<dyn Error>> {
        self.updated = Instant::now();
        let input = self.egui.take_egui_input(&self.window);
        let context = self.egui.egui_ctx().clone();
        let mut output = context.run_ui(input, |ui| app.show(ui));
        let delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        self.update_at = self.updated.checked_add(delay.max(FRAME));
        self.egui
            .handle_platform_output(&self.window, std::mem::take(&mut output.platform_output));

        let size = self.window.inner_size();
        let changed =
            size != self.size || output.shapes != self.shapes || !output.textures_delta.is_empty();
        self.size = size;
        self.shapes = output.shapes;
        self.raster.update_textures(&mut output.textures_delta);
        if changed {
            self.paint()?;
        }
        self.raster.free_textures(&mut output.textures_delta);
        Ok(())
    }

    fn paint(&mut self) -> Result<(), Box<dyn Error>> {
        let size = self.window.inner_size();
        // A minimized window has no size.
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        let context = self.egui.egui_ctx();
        let scale = context.pixels_per_point();
        let primitives = context.tessellate(self.shapes.clone(), scale);
        self.surface.resize(width, height)?;
        let mut buffer = self.surface.buffer_mut()?;
        let mut target = Target {
            width: size.width as usize,
            height: size.height as usize,
            pixels: &mut buffer,
        };
        self.raster.paint(&mut target, &primitives, scale);
        self.window.pre_present_notify();
        buffer.present()?;
        Ok(())
    }
}

fn draw_output(
    context: &egui::Context,
    mut output: FullOutput,
    raster: &mut Raster,
    to: &mut Target,
) {
    raster.update_textures(&mut output.textures_delta);
    let primitives = context.tessellate(output.shapes, output.pixels_per_point);
    raster.paint(to, &primitives, output.pixels_per_point);
    raster.free_textures(&mut output.textures_delta);
}

impl Handler {
    fn with_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        use_it: impl FnOnce(&mut Shown, &mut App) -> Result<(), Box<dyn Error>>,
    ) {
        if let Some(shown) = &mut self.shown
            && let Err(error) = use_it(shown, &mut self.app)
        {
            self.error = Some(error);
            event_loop.exit();
        }
        if self.app.is_replaced {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<Outside> for Handler {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shown.is_some() {
            return;
        }
        match Shown::open(event_loop, &self.title) {
            #[cfg_attr(not(windows), allow(unused_mut))]
            Ok(mut shown) => {
                #[cfg(windows)]
                shown
                    .egui
                    .init_accesskit(event_loop, &shown.window, self.proxy.clone());
                let window = shown.window.clone();
                self.shown = Some(shown);
                self.with_window(event_loop, Shown::update);
                window.set_visible(true);
                // The tray icon opens it, and then Windows may leave it behind other windows.
                window.focus_window();
                window.request_redraw();
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Outside) {
        let Some(shown) = &mut self.shown else { return };
        match event {
            Outside::Wake => {}
            #[cfg(windows)]
            Outside::Reader(event) => {
                use egui_winit::accesskit_winit::WindowEvent;
                let context = shown.egui.egui_ctx().clone();
                match event.window_event {
                    WindowEvent::InitialTreeRequested => context.enable_accesskit(),
                    WindowEvent::ActionRequested(request) => {
                        shown.egui.on_accesskit_action_request(request);
                    }
                    WindowEvent::AccessibilityDeactivated => context.disable_accesskit(),
                }
            }
        }
        shown.update_soon(FRAME);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(shown) = &mut self.shown else { return };
        let response = shown.egui.on_window_event(&shown.window, &event);
        match event {
            WindowEvent::RedrawRequested => {
                self.with_window(event_loop, |shown, _| shown.paint());
            }
            // Right away, or the edges stay empty while the owner drags them.
            WindowEvent::Resized(_) => self.with_window(event_loop, Shown::update),
            WindowEvent::CloseRequested if self.app.may_close() => event_loop.exit(),
            WindowEvent::CloseRequested => shown.update_soon(FRAME),
            WindowEvent::CursorMoved { .. } => shown.update_soon(MOUSE_FRAME),
            _ if response.repaint => shown.update_soon(FRAME),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let due = |shown: &Shown| shown.update_at.is_some_and(|at| at <= Instant::now());
        if self.shown.as_ref().is_some_and(due) {
            self.with_window(event_loop, Shown::update);
        }
        let next = self.shown.as_ref().and_then(|shown| shown.update_at);
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

/// Draws the app into a PPM file with the same code as the window, for screenshots.
/// `keys` are pressed first: `t` Tab, `e` Enter, `x` Escape, `s` Space, and digits are typed.
pub fn save_picture(
    app: &mut App,
    path: &str,
    (width, height): (f32, f32),
    scale: f32,
    keys: &str,
) -> std::io::Result<()> {
    /// Long enough for the demo commands to finish.
    const SETTLE: usize = 25;
    let context = egui::Context::default();
    look::style(&context);
    let mut raster = Raster::default();
    let pixel_size = [(width * scale) as usize, (height * scale) as usize];
    let mut pixels = vec![0; pixel_size[0] * pixel_size[1]];
    let wait = std::iter::repeat_n(None, SETTLE);
    let presses = wait
        .clone()
        .chain(keys.chars().flat_map(|key| [Some(key), None, None]))
        .chain(wait);
    for (frame, press) in presses.enumerate() {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height))),
            time: Some(frame as f64 * 0.05),
            focused: true,
            ..Default::default()
        };
        input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        input.events.extend(press.map(key_event));
        let output = context.run_ui(input, |ui| app.show(ui));
        let [width, height] = pixel_size;
        let mut target = Target {
            width,
            height,
            pixels: &mut pixels,
        };
        draw_output(&context, output, &mut raster, &mut target);
        std::thread::sleep(Duration::from_millis(50));
    }
    write_ppm(path, pixel_size, &pixels)
}

fn write_ppm(path: &str, [width, height]: [usize; 2], pixels: &[u32]) -> std::io::Result<()> {
    let mut file = format!("P6 {width} {height} 255\n").into_bytes();
    file.extend(
        pixels
            .iter()
            .flat_map(|p| p.to_be_bytes().into_iter().skip(1)),
    );
    std::fs::write(path, file)
}

/// All icons at their real sizes, and 4 times as large, on a light and a dark taskbar.
pub fn save_tray_picture(path: &str) -> std::io::Result<()> {
    const SIZES: [u32; 4] = [16, 20, 24, 32];
    const KINDS: [Kind; 5] = [
        Kind::Frozen,
        Kind::Thawed,
        Kind::Problem,
        Kind::Busy,
        Kind::Program,
    ];
    const CELL: usize = 136;
    const ROW: usize = 190;
    let [width, height] = [CELL * SIZES.len() * 2, ROW * KINDS.len()];
    let mut pixels: Vec<u32> = (0..width * height)
        .map(|i| {
            if i % width < width / 2 {
                0xEE_F1_F5
            } else {
                0x1C_1F_24
            }
        })
        .collect();
    for (row, kind) in KINDS.into_iter().enumerate() {
        for (column, size) in SIZES.into_iter().cycle().take(SIZES.len() * 2).enumerate() {
            let image = icon::rgba(kind, size);
            for (zoom, top) in [(1, 6), (4, 50)] {
                for (i, [r, g, b, a]) in image.as_chunks::<4>().0.iter().enumerate() {
                    let at = (i % size as usize * zoom, i / size as usize * zoom);
                    let start = (row * ROW + top + at.1) * width + column * CELL + 4 + at.0;
                    for y in 0..zoom {
                        for pixel in &mut pixels[start + y * width..][..zoom] {
                            let old = pixel.to_be_bytes();
                            let mix = |new: u8, old: u8| {
                                let a = u32::from(*a);
                                ((u32::from(new) * a + u32::from(old) * (255 - a)) / 255) as u8
                            };
                            *pixel = u32::from_be_bytes([
                                0,
                                mix(*r, old[1]),
                                mix(*g, old[2]),
                                mix(*b, old[3]),
                            ]);
                        }
                    }
                }
            }
        }
    }
    write_ppm(path, [width, height], &pixels)
}

fn key_event(key: char) -> egui::Event {
    let key = match key {
        't' => egui::Key::Tab,
        'e' => egui::Key::Enter,
        'x' => egui::Key::Escape,
        's' => egui::Key::Space,
        text => return egui::Event::Text(text.into()),
    };
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}
