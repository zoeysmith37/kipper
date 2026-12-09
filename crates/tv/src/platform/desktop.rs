//! The desktop build: a resizable window (1280x720 to start, `KIPPER_WINDOW=1920x1080` for another size; F11 for
//! full screen) with desktop OpenGL, arrow keys, Enter and Escape for Back; letters typed go straight into fields
//! (Backspace deletes there, and is Back elsewhere). `KIPPER_SHOT=<file.png>` saves frame `KIPPER_SHOT_FRAME` (default 90) and quits.
//! `KIPPER_KEYS=ok,right,w60,down` presses keys on its own, one every 12 frames from frame 30 (`wN` waits N frames;
//! `m960:540` moves the pointer there, in UI pixels, `click` clicks, `wheel2`/`wheel-1` turns the wheel, `t:word` types it). The mouse
//! is the Magic Remote's pointer: its button clicks and its wheel scrolls.
//! `KIPPER_LANG=en` (or es, pt, fr, de, it) stands in for the TV's menu language.

use std::collections::VecDeque;
use std::num::NonZeroU32;

use anyhow::{Context, Result, anyhow};
use glow::HasContext;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::window::{Window, WindowId};

use super::{App, Input, Key};

thread_local! {
    /// The clipboard, opened on first use (kept: on X11 the copied text lives as long as it does).
    static CLIPBOARD: std::cell::RefCell<Option<arboard::Clipboard>> = const { std::cell::RefCell::new(None) };
}

fn with_clipboard<T>(f: impl FnOnce(&mut arboard::Clipboard) -> Option<T>) -> Option<T> {
    CLIPBOARD.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            *cell = arboard::Clipboard::new().ok();
        }
        cell.as_mut().and_then(f)
    })
}

fn get_clipboard() -> Option<String> {
    with_clipboard(|c| c.get_text().ok())
}

pub fn set_clipboard(text: &str) {
    with_clipboard(|c| c.set_text(text.to_string()).ok());
}
use crate::gfx::{GlFlavor, Renderer};

struct Running {
    window: Window,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    renderer: Renderer,
}

struct Simulator<A: App> {
    app: A,
    running: Option<Running>,
    input: Vec<Input>,
    /// Ctrl held, for paste and copy
    ctrl: bool,
    /// the trackpad's scroll not yet a whole notch
    wheel: f64,
    frame: u32,
    shot: Option<(String, u32)>,
    /// keys to press on their own, and the frame the next one goes at
    script: VecDeque<String>,
    next_key: u32,
    error: Option<anyhow::Error>,
}

pub fn run(app: impl App + 'static) -> Result<()> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let shot = std::env::var("KIPPER_SHOT").ok().map(|path| {
        let frame = std::env::var("KIPPER_SHOT_FRAME").ok().and_then(|f| f.parse().ok()).unwrap_or(90);
        (path, frame)
    });
    let script = std::env::var("KIPPER_KEYS")
        .map(|keys| keys.split(',').map(|key| key.trim().to_lowercase()).filter(|key| !key.is_empty()).collect())
        .unwrap_or_default();
    let mut simulator =
        Simulator { app, running: None, input: Vec::new(), wheel: 0.0, frame: 0, shot, script, next_key: 30, error: None, ctrl: false };
    event_loop.run_app(&mut simulator)?;
    match simulator.error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

impl<A: App> Simulator<A> {
    fn create(&mut self, event_loop: &ActiveEventLoop) -> Result<Running> {
        let attributes = Window::default_attributes()
            .with_title("Kipper")
            .with_inner_size(window_size())
            .with_min_inner_size(LogicalSize::new(640.0, 360.0))
            .with_resizable(true);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attributes))
            .build(event_loop, ConfigTemplateBuilder::new().with_alpha_size(8), |mut configs| {
                configs.next().expect("a GL config")
            })
            .map_err(|e| anyhow!("{e}"))?;
        let window = window.context("no window")?;
        let raw = window.window_handle().ok().map(|handle| handle.as_raw());
        let display = config.display();
        let attributes = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 2))))
            .with_profile(GlProfile::Core)
            .build(raw);
        let context = unsafe { display.create_context(&config, &attributes)? };
        let surface_attributes = window.build_surface_attributes(Default::default())?;
        let surface = unsafe { display.create_window_surface(&config, &surface_attributes)? };
        let context = context.make_current(&surface)?;
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::new(1).unwrap()));
        let gl = unsafe { glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name)) };
        let mut renderer = unsafe { Renderer::new(gl, GlFlavor::DesktopCore)? };
        // screenshots read the frame back: there must always be one
        // KIPPER_DRAW_CHANGES: frames the same as the last aren't drawn, as on the TV (to count them; the window may show old buffers)
        renderer.always_draw = std::env::var_os("KIPPER_DRAW_CHANGES").is_none();
        Ok(Running { window, surface, context, renderer })
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(running) = self.running.as_mut() else { return };
        let size = running.window.inner_size();
        while self.frame >= self.next_key
            && let Some(token) = self.script.pop_front()
        {
            self.next_key = self.frame + 12;
            let input = match token.as_str() {
                "up" => Input::Key(Key::Up),
                "down" => Input::Key(Key::Down),
                "left" => Input::Key(Key::Left),
                "right" => Input::Key(Key::Right),
                "ok" => Input::Key(Key::Ok),
                "back" => Input::Key(Key::Back),
                "pgup" => Input::Key(Key::PageUp),
                "pgdn" => Input::Key(Key::PageDown),
                "click" => Input::Click,
                typed if typed.starts_with("t:") => {
                    self.input.extend(typed[2..].chars().map(Input::Text));
                    continue;
                }
                wheel if wheel.starts_with("wheel") => Input::Wheel(wheel[5..].parse().unwrap_or(1)),
                at if at.starts_with('m') && at.contains(':') => {
                    let (x, y) = at[1..].split_once(':').unwrap_or_default();
                    Input::Move(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0))
                }
                wait => {
                    self.next_key = self.frame + wait.trim_start_matches('w').parse::<u32>().unwrap_or(0);
                    continue;
                }
            };
            self.input.push(input);
        }
        let input = std::mem::take(&mut self.input);
        running.renderer.resize(size.width, size.height);
        let keep = self.app.frame(&mut running.renderer, &input);
        self.frame += 1;
        if let Some((path, frame)) = &self.shot
            && self.frame == *frame
        {
            if let Err(error) = save_shot(&running.renderer.gl, size.width, size.height, path) {
                eprintln!("screenshot failed: {error:#}");
            }
            event_loop.exit();
        }
        if let Err(error) = running.surface.swap_buffers(&running.context) {
            self.error = Some(error.into());
            event_loop.exit();
        }
        if !keep {
            event_loop.exit();
        }
        running.window.request_redraw();
    }
}

impl<A: App> ApplicationHandler for Simulator<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_none() {
            match self.create(event_loop) {
                Ok(running) => {
                    running.window.request_redraw();
                    self.running = Some(running);
                }
                Err(error) => {
                    self.error = Some(error);
                    event_loop.exit();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(modifiers) => self.ctrl = modifiers.state().control_key(),
            // Ctrl+V pastes into the field as if typed; Ctrl+C copies the field's text
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && self.ctrl && matches!(&event.logical_key, WinitKey::Character(c) if c.eq_ignore_ascii_case("v")) =>
            {
                if let Some(text) = get_clipboard() {
                    self.input.extend(text.chars().filter(|c| !c.is_control()).map(Input::Text));
                }
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && self.ctrl && matches!(&event.logical_key, WinitKey::Character(c) if c.eq_ignore_ascii_case("c")) =>
            {
                self.input.push(Input::Copy);
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Released => super::key_released(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let key = match event.logical_key {
                    WinitKey::Named(NamedKey::ArrowUp) => Key::Up,
                    WinitKey::Named(NamedKey::ArrowDown) => Key::Down,
                    WinitKey::Named(NamedKey::ArrowLeft) => Key::Left,
                    WinitKey::Named(NamedKey::ArrowRight) => Key::Right,
                    WinitKey::Named(NamedKey::Enter) => Key::Ok,
                    WinitKey::Named(NamedKey::Escape) => Key::Back,
                    WinitKey::Named(NamedKey::PageUp) => Key::PageUp,
                    WinitKey::Named(NamedKey::PageDown) => Key::PageDown,
                    WinitKey::Named(NamedKey::Backspace) => {
                        self.input.push(Input::Text('\u{8}'));
                        return;
                    }
                    WinitKey::Named(NamedKey::F11) => {
                        if let Some(running) = self.running.as_ref() {
                            let full = running.window.fullscreen().is_some();
                            running.window.set_fullscreen((!full).then_some(winit::window::Fullscreen::Borderless(None)));
                        }
                        return;
                    }
                    _ => {
                        for c in event.text.as_deref().unwrap_or("").chars().filter(|c| !c.is_control()) {
                            self.input.push(Input::Text(c));
                        }
                        return;
                    }
                };
                self.input.push(Input::Key(key));
            }
            WindowEvent::CursorMoved { position, .. } => {
                // the window's physical pixels to the UI's 1920 across (a window that isn't 16:9 stretches the UI: keep it 16:9 for now)
                let width = self.running.as_ref().map_or(1920, |running| running.window.inner_size().width).max(1);
                let scale = 1920.0 / width as f64;
                if let Some(Input::Move(..)) = self.input.last() {
                    self.input.pop();
                }
                self.input.push(Input::Move((position.x * scale) as f32, (position.y * scale) as f32));
            }
            WindowEvent::CursorLeft { .. } => self.input.push(Input::Leave),
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                self.input.push(Input::Click)
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // up the screen is a negative notch, as on the TV
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y as f64,
                    MouseScrollDelta::PixelDelta(position) => {
                        self.wheel -= position.y / 40.0;
                        let whole = self.wheel.trunc();
                        self.wheel -= whole;
                        whole
                    }
                };
                if notches != 0.0 {
                    self.input.push(Input::Wheel(notches as i32));
                }
            }
            _ => {}
        }
    }
}

/// The window's starting size: `KIPPER_WINDOW=WxH` (physical pixels: screenshots come out that size), else 1280x720.
fn window_size() -> winit::dpi::Size {
    let wanted = std::env::var("KIPPER_WINDOW").ok().and_then(|text| {
        let (w, h) = text.split_once('x')?;
        Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
    });
    match wanted {
        Some((w, h)) => winit::dpi::PhysicalSize::new(w, h).into(),
        None => LogicalSize::new(1280.0, 720.0).into(),
    }
}

fn save_shot(gl: &glow::Context, width: u32, height: u32, path: &str) -> Result<()> {
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    unsafe {
        gl.read_pixels(
            0,
            0,
            width as i32,
            height as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut pixels)),
        );
    }
    // GL rows go bottom-up
    let row = (width * 4) as usize;
    let flipped: Vec<u8> = pixels.chunks(row).rev().flatten().copied().collect();
    image::save_buffer(path, &flipped, width, height, image::ColorType::Rgba8)?;
    Ok(())
}
