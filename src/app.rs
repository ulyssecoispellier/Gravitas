//! The application: owns the window, the simulation and the renderer, and reacts to events.

use bytemuck::Zeroable;
use glam::{DQuat, DVec3, Mat4, Vec3};
use std::f64::consts::{PI, TAU};
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::camera::Camera;
use crate::physics::{Body, orbit_speed, step_euler};
use crate::renderer::{BodiesUniform, MAX_BODIES, PushConstants, RayPushConstants, Renderer};

const DT: f64 = 1e-5; // size of one physics step, in years

// The Solar System at real scale, in astronomical units:
// distances and radii in AU (Sun–Earth = 1), time in years, masses in Sun masses (G = 4π²)
const SUN_MASS: f64 = 1.0;
const SUN_RADIUS: f64 = 4.65e-3;
const SUN_COLOUR: [f32; 3] = [1.0, 0.97, 0.92]; // white (yellow only through an atmosphere)

/// One planet's starting data.
struct BodyData {
    /// Shown in the Celestial Bodies panel
    name: &'static str,
    /// Distance from the Sun (AU)
    distance: f64,
    /// Mass, relative to the Sun
    mass: f64,
    /// Real radius (AU)
    radius: f64,
    /// Base colour (r, g, b)
    colour: [f32; 3],
    /// Atmosphere: rgb = scattering strength per colour (β, per planet radius), w = outer radius ÷ planet radius (0 = none)
    atmosphere: [f32; 4],
    /// Haze (Mie: dust, droplets): rgb = scattering strength per colour (β), w = forward bias g (0 = even, → 1 = forward)
    haze: [f32; 4],
    /// Axial tilt (degrees): angle between the spin axis and the orbit's axis. Above 90° = upside down (spins backwards)
    tilt: f64,
    /// Rotation period (Earth days, sidereal): time for one full turn on itself
    day: f64,
}

const BODIES: [BodyData; 8] = [
    BodyData {
        name: "Mercury",
        distance: 0.387,
        mass: 1.66e-7,
        radius: 1.631e-5,
        colour: [0.6, 0.58, 0.55],
        atmosphere: [0.0, 0.0, 0.0, 0.0],
        haze: [0.0, 0.0, 0.0, 0.0],
        tilt: 0.03,
        day: 58.65,
    },
    BodyData {
        name: "Venus",
        distance: 0.723,
        mass: 2.45e-6,
        radius: 4.045e-5,
        colour: [0.9, 0.8, 0.55],
        atmosphere: [6.0, 5.0, 3.5, 1.12],
        haze: [2.0, 2.0, 1.8, 0.7],
        tilt: 177.4,
        day: 243.0,
    },
    BodyData {
        name: "Earth",
        distance: 1.000,
        mass: 3.003e-6,
        radius: 4.259e-5,
        colour: [0.3, 0.5, 0.9],
        atmosphere: [1.5, 3.6, 8.8, 1.15],
        haze: [0.8, 0.8, 0.8, 0.76],
        tilt: 23.44,
        day: 0.9973,
    },
    BodyData {
        name: "Mars",
        distance: 1.524,
        mass: 3.23e-7,
        radius: 2.266e-5,
        colour: [0.8, 0.4, 0.25],
        atmosphere: [0.6, 0.35, 0.2, 1.06],
        haze: [0.3, 0.4, 0.6, 0.8],
        tilt: 25.19,
        day: 1.026,
    },
    BodyData {
        name: "Jupiter",
        distance: 5.203,
        mass: 9.55e-4,
        radius: 4.673e-4,
        colour: [0.85, 0.7, 0.5],
        atmosphere: [2.0, 1.6, 1.0, 1.05],
        haze: [0.5, 0.45, 0.4, 0.7],
        tilt: 3.13,
        day: 0.4135,
    },
    BodyData {
        name: "Saturn",
        distance: 9.537,
        mass: 2.86e-4,
        radius: 3.893e-4,
        colour: [0.9, 0.8, 0.55],
        atmosphere: [2.0, 1.7, 1.1, 1.05],
        haze: [0.5, 0.45, 0.4, 0.7],
        tilt: 26.73,
        day: 0.444,
    },
    BodyData {
        name: "Uranus",
        distance: 19.19,
        mass: 4.37e-5,
        radius: 1.695e-4,
        colour: [0.6, 0.85, 0.9],
        atmosphere: [0.8, 2.5, 3.0, 1.08],
        haze: [0.2, 0.2, 0.2, 0.7],
        tilt: 97.77,
        day: 0.718,
    },
    BodyData {
        name: "Neptune",
        distance: 30.07,
        mass: 5.15e-5,
        radius: 1.646e-4,
        colour: [0.3, 0.45, 0.95],
        atmosphere: [0.6, 1.8, 5.0, 1.08],
        haze: [0.2, 0.2, 0.2, 0.7],
        tilt: 28.32,
        day: 0.671,
    },
];

/// One moon on rails: a fixed circular orbit around its planet (no gravity, see README).
struct MoonData {
    /// Shown in the Celestial Bodies panel, under its planet
    name: &'static str,
    /// Index of its planet in `bodies` (Earth = 3, Jupiter = 5, Saturn = 6, Neptune = 8)
    parent: usize,
    /// Distance from the planet's centre (AU)
    distance: f64,
    /// Time for one orbit, in years (negative = retrograde)
    period: f64,
    /// Real radius (AU)
    radius: f64,
    /// Base colour (r, g, b), also its average albedo
    colour: [f32; 3],
    /// Atmosphere: rgb = scattering strength per colour (β, per moon radius), w = outer radius ÷ moon radius (0 = none)
    atmosphere: [f32; 4],
    /// Haze (Mie: dust, droplets): rgb = scattering strength per colour (β), w = forward bias g (0 = even, → 1 = forward)
    haze: [f32; 4],
}

/// A camera flight in progress, from where the camera was to a newly focused body
struct Flight {
    /// The body we leave: the camera keeps following it while it climbs
    from_slot: usize,
    /// Camera distance when the flight started (AU)
    from_distance: f64,
    /// The body we fly to (GPU slot numbering)
    to_slot: usize,
    /// Camera distance on arrival: 5× the destination's radius (AU)
    to_distance: f64,
    /// Highest distance, reached during the cruise: about the length of the trip
    peak: f64,
    /// Real seconds since the flight started
    elapsed: f64,
    /// Length of the climb and the descent (s): longer when the zoom has further to go
    climb: f64,
    descent: f64,
}

/// Major moons, written to GPU slots 9..15 every frame. Real distances (AU) and periods (years)
const MOONS: [MoonData; 7] = [
    MoonData {
        name: "Moon",
        parent: 3,
        distance: 2.570e-3,
        period: 0.0748,
        radius: 1.161e-5,
        colour: [0.6, 0.6, 0.58],
        atmosphere: [0.0, 0.0, 0.0, 0.0],
        haze: [0.0, 0.0, 0.0, 0.0],
    },
    MoonData {
        name: "Io",
        parent: 5,
        distance: 2.820e-3,
        period: 0.00485,
        radius: 1.218e-5,
        colour: [0.9, 0.8, 0.4],
        atmosphere: [0.0, 0.0, 0.0, 0.0],
        haze: [0.0, 0.0, 0.0, 0.0],
    },
    MoonData {
        name: "Europa",
        parent: 5,
        distance: 4.486e-3,
        period: 0.00972,
        radius: 1.043e-5,
        colour: [0.85, 0.8, 0.7],
        atmosphere: [0.0, 0.0, 0.0, 0.0],
        haze: [0.0, 0.0, 0.0, 0.0],
    },
    MoonData {
        name: "Ganymede",
        parent: 5,
        distance: 7.155e-3,
        period: 0.0196,
        radius: 1.761e-5,
        colour: [0.6, 0.55, 0.5],
        atmosphere: [0.0, 0.0, 0.0, 0.0],
        haze: [0.0, 0.0, 0.0, 0.0],
    },
    MoonData {
        name: "Callisto",
        parent: 5,
        distance: 1.2585e-2,
        period: 0.0457,
        radius: 1.611e-5,
        colour: [0.4, 0.37, 0.33],
        atmosphere: [0.0, 0.0, 0.0, 0.0],
        haze: [0.0, 0.0, 0.0, 0.0],
    },
    MoonData {
        name: "Titan",
        parent: 6,
        distance: 8.168e-3,
        period: 0.0436,
        radius: 1.721e-5,
        colour: [0.8, 0.6, 0.3],
        atmosphere: [0.3, 0.4, 0.6, 1.3],
        haze: [1.5, 1.0, 0.4, 0.6],
    },
    MoonData {
        name: "Triton",
        parent: 8,
        distance: 2.371e-3,
        period: -0.0161,
        radius: 9.04e-6,
        colour: [0.75, 0.7, 0.7],
        atmosphere: [0.0, 0.0, 0.0, 0.0],
        haze: [0.0, 0.0, 0.0, 0.0],
    },
];

/// Index of the textured body in `bodies` (Sun = 0, Mercury = 1, Venus = 2, Earth = 3)
const EARTH: usize = 3;
/// Zoom speed during a flight's climb and descent: ×10 every half second, on every trip
const ZOOM_RATE: f64 = std::f64::consts::LN_10 / 0.5;
/// How long the cruise (crossing space at the peak) lasts, in real seconds
const CRUISE: f64 = 1.0;

/// Everything the program keeps between two events.
///
/// Field order matters: Rust drops fields from top to bottom, and the renderer
/// must be destroyed **before** the window it draws into.
pub struct App {
    /// The Vulkan renderer. `None` until the window exists (see `resumed`)
    renderer: Option<Renderer>,
    /// The OS window. `None` until `resumed`
    window: Option<Window>,
    /// All the bodies of the simulation (Sun first)
    bodies: Vec<Body>,
    /// Base colour of each body, same order as `bodies`
    colours: Vec<[f32; 3]>,
    /// Atmosphere of each body, same order as `bodies` (Sun: none)
    atmospheres: Vec<[f32; 4]>,
    /// Haze of each body, same order as `bodies` (Sun: none)
    haze: Vec<[f32; 4]>,
    /// Number of frames drawn so far
    frame: u64,
    /// When the previous frame started, to measure how much time passed
    last_frame: Instant,
    /// Frames drawn since the window title last showed the FPS
    fps_frames: u32,
    /// Real seconds since the window title last showed the FPS
    fps_timer: f64,
    /// Real time not simulated yet (see the fixed timestep loop)
    accumulator: f64,
    /// Simulated time since start, in sim seconds (drives the moons)
    sim_time: f64,
    /// The orbit camera, controlled with the mouse
    camera: Camera,
    /// Is the left mouse button held down?
    dragging: bool,
    /// Right mouse button held: dragging pans the view
    panning: bool,
    /// Mouse position at the previous `CursorMoved` event
    last_cursor: (f64, f64),
    /// Simulated years per real second (time speed): ← / → halve / double it
    sim_speed: f64,
    /// Retro dithering post-effect on/off (C key)
    retro: bool,
    /// Draw the 3D scene at half resolution, stretched to the screen by the post pass (H key, for fps)
    half_res: bool,
    /// Draw the old mesh planets on top of the ray-traced ones (M key, for comparison)
    show_meshes: bool,
    /// The body the camera follows (GPU slot: 0 = Sun, 1..8 = planets, 9..15 = moons)
    focus: usize,
    /// Shift / Ctrl / Alt / Cmd currently held (for Shift+Tab)
    modifiers: ModifiersState,
    /// The camera flight in progress, if any (None = just following `focus`)
    flight: Option<Flight>,
    /// egui's state: runs the UI description each frame and remembers what is open
    egui_ctx: egui::Context,
    /// Turns winit events into egui input. None until the window exists (see `resumed`)
    egui_state: Option<egui_winit::State>,
}

// winit calls these methods when something happens (the app starts, a key is pressed...)
impl ApplicationHandler for App {
    /// Called when the app is ready to show a window: create it, then the renderer.
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attributes = Window::default_attributes().with_title("Gravitas");
        //.with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));

        let window = event_loop.create_window(attributes).unwrap();

        // egui's input translator: needs the window (screen scale, clipboard)
        self.egui_state = Some(egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        ));

        // Atmosphere size (w) of every GPU slot, for the renderer's lookup tables
        let mut tops = [0.0f32; 16];
        for (i, body) in BODIES.iter().enumerate() {
            tops[i + 1] = body.atmosphere[3];
        }
        for (m, moon) in MOONS.iter().enumerate() {
            tops[m + 9] = moon.atmosphere[3];
        }
        self.renderer = Some(Renderer::new(&window, &tops).unwrap());

        // The renderer needs the window, to draw into it
        self.window = Some(window);

        // Ask for the first frame. Each frame then asks for the next one (macOS won't do it for us)
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Called for every window event (input, resize, redraw...).
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        // egui sees every event first. If it used it (a click on the panel), the camera ignores it.
        // Keys always reach the app: egui marks Tab as used (widget focus), but there's no text field
        if let (Some(state), Some(window)) = (&mut self.egui_state, &self.window) {
            let response = state.on_window_event(window, &event);
            if response.consumed && !matches!(event, WindowEvent::KeyboardInput { .. }) {
                return;
            }
        }

        match event {
            // The window's red button
            WindowEvent::CloseRequested => event_loop.exit(),
            // Keys: Escape quits, ↑/↓ change the field of view, R recentres, then the groups below
            WindowEvent::KeyboardInput { event, .. } => {
                // Match the key and its state together, as a tuple
                match (event.logical_key, event.state) {
                    (Key::Named(NamedKey::Escape), ElementState::Pressed) => event_loop.exit(),
                    (Key::Named(NamedKey::ArrowUp), ElementState::Pressed) => {
                        self.camera.fov_ctrl(true)
                    }
                    (Key::Named(NamedKey::ArrowDown), ElementState::Pressed) => {
                        self.camera.fov_ctrl(false)
                    }
                    // R (or Shift+R): back to the Sun
                    (Key::Character(key), ElementState::Pressed)
                        if key.eq_ignore_ascii_case("r") =>
                    {
                        self.camera.reset()
                    }
                    // Named keys: ← / → halve / double the time speed, Tab / Shift+Tab switch body
                    (Key::Named(named_key), ElementState::Pressed) => match named_key {
                        NamedKey::ArrowLeft => {
                            self.sim_speed = (self.sim_speed / 2.0).clamp(0.0, 50.0)
                        }
                        NamedKey::ArrowRight => {
                            self.sim_speed = (self.sim_speed * 2.0).clamp(0.0, 50.0)
                        }
                        // Tab / Shift+Tab: focus the next / previous body, framed at 5× its radius
                        NamedKey::Tab if self.modifiers.shift_key() => {
                            self.start_flight((self.focus + 15) % 16);
                        }
                        NamedKey::Tab => {
                            self.start_flight((self.focus + 1) % 16);
                        }
                        _ => (),
                    },
                    // Letters: C = retro dithering on/off, M = show the mesh planets, H = half resolution on/off
                    (Key::Character(key), ElementState::Pressed) => match key.as_str() {
                        "c" | "C" => self.retro = !self.retro,
                        "m" | "M" => self.show_meshes = !self.show_meshes,
                        "h" | "H" => self.half_res = !self.half_res,
                        _ => (),
                    },
                    // Any other key (or a key release): do nothing
                    (_, _) => (),
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            // Time to draw a frame: advance the physics, then render
            WindowEvent::RedrawRequested => {
                // UI: give egui this frame's input, describe the panel, then handle what it returns
                // Slot clicked in the panel this frame, if any. Declared out here: the flight can
                // only start once egui's borrows of `self` have ended (after the `if let` below)
                let mut selected_body = None;
                // The panel's triangles and the screen scale, filled below, used by draw_frame later
                let mut egui_triangles = Vec::new();
                let mut pixels_per_point = 1.0;
                if let (Some(state), Some(window)) = (&mut self.egui_state, &self.window) {
                    let mut egui_outputs =
                        self.egui_ctx.run_ui(state.take_egui_input(window), |ui| {
                            // Fixed 180-point width (egui's default is 320); it only grows taller when a section opens
                            egui::Window::new("Celestial Bodies")
                                .resizable(false)
                                .default_width(180.0)
                                .show(ui.ctx(), |ui| {
                                    // The Sun (slot 0), highlighted while the camera follows it
                                    if ui
                                        .selectable_label(
                                            if self.focus == 0 { true } else { false },
                                            "Sun",
                                        )
                                        .clicked()
                                    {
                                        // Only remember it: `self` is still borrowed by egui here
                                        selected_body = Some(0);
                                    }
                                    // One entry per planet: index in BODIES + 1 = GPU slot (1..8)
                                    ui.collapsing("Planets", |planets_ui| {
                                        for body_idx in 0..BODIES.len() {
                                            if planets_ui
                                                .selectable_label(
                                                    if self.focus == body_idx + 1 {
                                                        true
                                                    } else {
                                                        false
                                                    },
                                                    BODIES[body_idx].name,
                                                )
                                                .clicked()
                                            {
                                                selected_body = Some(body_idx + 1);
                                            }
                                        }
                                    });
                                    // One entry per moon: index in MOONS + 9 = GPU slot (9..15)
                                    ui.collapsing("Satelites", |satelites_ui| {
                                        for body_idx in 0..MOONS.len() {
                                            if satelites_ui
                                                .selectable_label(
                                                    if self.focus == body_idx + 9 {
                                                        true
                                                    } else {
                                                        false
                                                    },
                                                    MOONS[body_idx].name,
                                                )
                                                .clicked()
                                            {
                                                selected_body = Some(body_idx + 9);
                                            }
                                        }
                                    });
                                });
                            // Time speed, pinned to the top-right corner so the bodies list never covers it
                            egui::Window::new("Time")
                                .resizable(false)
                                .default_width(180.0)
                                .anchor(egui::Align2::RIGHT_TOP, [-10.0, 10.0])
                                .show(ui.ctx(), |ui| {
                                    ui.label(format!("Years/Second : {:.3}", self.sim_speed));
                                    ui.label(format!(
                                        "Days/Second : {:.3}",
                                        self.sim_speed * 365.25
                                    ));
                                    ui.label(format!(
                                        "Hours/Second : {:.3}",
                                        self.sim_speed * 365.25 * 24.0
                                    ));
                                });
                        });

                    // Cursor shape, clipboard… that egui asked the OS for
                    state.handle_platform_output(window, egui_outputs.platform_output);
                    // Shapes (boxes, text) → triangles the GPU can draw; 2 pixels per point on Retina
                    pixels_per_point = egui_outputs.pixels_per_point;
                    egui_triangles = self
                        .egui_ctx
                        .tessellate(egui_outputs.shapes, pixels_per_point);
                    // Font image changes: the renderer keeps its GPU copy up to date
                    if let Some(renderer) = &mut self.renderer {
                        renderer
                            .create_egui_texture(&egui_outputs.textures_delta)
                            .unwrap();
                    }
                    // Applied (or not needed): empty it so egui doesn't panic when it's dropped
                    egui_outputs.textures_delta.clear();
                }
                // A body was clicked: fly there (needs `&mut self`, free again now)
                if let Some(slot) = selected_body {
                    self.start_flight(slot);
                }

                // How much real time passed since the last frame?
                let now = Instant::now();
                let frame_time = (now - self.last_frame).as_secs_f64();
                self.last_frame = now;

                // Fixed timestep: run as many DT-sized physics steps as fit in that time.
                // The leftover stays in the accumulator for the next frame.
                self.accumulator += frame_time * self.sim_speed;
                while self.accumulator >= DT {
                    step_euler(&mut self.bodies, DT);
                    self.sim_time += DT;
                    self.accumulator -= DT;
                }

                self.frame += 1;

                // FPS counter: average over ~1 s, shown in the window title (fps + ms per frame)
                self.fps_frames += 1;
                self.fps_timer += frame_time;

                if self.fps_timer >= 1.0 {
                    let fps = self.fps_frames as f64 / self.fps_timer;
                    if let Some(window) = &self.window {
                        window
                            .set_title(&format!("Gravitas: {fps:.0} fps ({:.1} ms)", 1000.0 / fps));
                    }
                    self.fps_frames = 0;
                    self.fps_timer = 0.0;
                }

                // Camera: fly towards the newly focused body, or follow it
                if let Some(flight) = &mut self.flight {
                    flight.elapsed += frame_time;
                    let time = flight.elapsed;
                    let cruise_end = flight.climb + CRUISE;

                    // Distance: constant-speed zoom out, cruise at the peak, constant-speed zoom in.
                    // exp(rate × time): the distance changes by the same % every frame
                    let distance = if time < flight.climb {
                        flight.from_distance * (ZOOM_RATE * time).exp()
                    } else if time < cruise_end {
                        flight.peak
                    } else {
                        // max: the last frame must not overshoot inside the destination
                        (flight.peak * (-ZOOM_RATE * (time - cruise_end)).exp())
                            .max(flight.to_distance)
                    };
                    self.camera.set_distance(distance);

                    // Target: crosses space during the cruise (smoothstep). Both ends are read
                    // every frame: the bodies keep moving along their orbits during the flight
                    let u = ((time - flight.climb) / CRUISE).clamp(0.0, 1.0);
                    let s = u * u * (3.0 - 2.0 * u);
                    let from_target = Self::body_pos(&self.bodies, self.sim_time, flight.from_slot);
                    let to_target = Self::body_pos(&self.bodies, self.sim_time, flight.to_slot);
                    self.camera.set_target(from_target.lerp(to_target, s));

                    if time >= cruise_end + flight.descent {
                        self.flight = None;
                    }
                } else {
                    self.camera
                        .set_target(Self::body_pos(&self.bodies, self.sim_time, self.focus));
                }

                // Minimized window = 0×0: there is no swapchain to draw into, so skip drawing (the sim keeps running)
                let minimized = self.window.as_ref().map_or(false, |w| {
                    w.inner_size().width == 0 || w.inner_size().height == 0
                });
                if !minimized {
                    if let Some(renderer) = &mut self.renderer {
                        let aspect = renderer.aspect();

                        // The camera's lens, then its position
                        let projection = self.camera.projection(aspect);

                        let view = self.camera.view();
                        let eye = self.camera.eye();

                        // Body 0 plays the star: everything is lit from its position
                        let star_pos = self.bodies[0].pos() - eye;

                        // One box of push constants per body: its matrix, its position, the light's position
                        let pushes: Vec<PushConstants> = self
                            .bodies
                            .iter()
                            .enumerate()
                            .skip(1)
                            .map(|(i, body)| {
                                let pos = body.pos() - eye;
                                // Right to left: scale the unit sphere to the body's radius, then move it into place
                                let model =
                                    Mat4::from_translation(Vec3 {
                                        x: pos.x as f32,
                                        y: pos.y as f32,
                                        z: pos.z as f32,
                                    }) * Mat4::from_scale(Vec3::splat(body.radius() as f32));

                                PushConstants {
                                    transform: (projection * view * model).to_cols_array(),
                                    body_pos: [
                                        pos.x as f32,
                                        pos.y as f32,
                                        pos.z as f32,
                                        0.0, // unused (padding)
                                    ],
                                    light_pos: [
                                        star_pos.x as f32,
                                        star_pos.y as f32,
                                        star_pos.z as f32,
                                        0.0,
                                    ],
                                    info: [
                                        body.radius() as f32,
                                        // Glow flag (star)
                                        if i == 0 { 1.0 } else { 0.0 },
                                        // Texture flag (Earth)
                                        if i == EARTH { 1.0 } else { 0.0 },
                                        0.0,
                                    ],
                                    colour: [
                                        self.colours[i][0],
                                        self.colours[i][1],
                                        self.colours[i][2],
                                        0.0,
                                    ],
                                }
                            })
                            .collect();

                        // Ray-tracing pass data: screen → world matrix, camera position, Sun (centre + radius)
                        let ray_push = RayPushConstants {
                            view_proj: (projection * view).to_cols_array(),
                            camera_pos: [0.0, 0.0, 0.0, (self.frame % 65536) as f32],
                            sun: [
                                star_pos.x as f32,
                                star_pos.y as f32,
                                star_pos.z as f32,
                                self.bodies[0].radius() as f32,
                            ],
                        };

                        // Every body's position + radius, for the shadow rays (unused slots stay at radius 0)
                        let mut bodies_data = BodiesUniform::zeroed();
                        // Every slot starts with "no rotation" (x, y, z, w) = (0, 0, 0, 1). All zeros would squash vectors to 0
                        for i in 0..16 {
                            bodies_data.spins[i] = [0.0, 0.0, 0.0, 1.0];
                        }
                        for (i, body) in self.bodies.iter().enumerate().take(MAX_BODIES) {
                            let pos = body.pos() - eye;
                            bodies_data.bodies[i] = [
                                pos.x as f32,
                                pos.y as f32,
                                pos.z as f32,
                                body.radius() as f32,
                            ];
                            bodies_data.colours[i] = [
                                self.colours[i][0],
                                self.colours[i][1],
                                self.colours[i][2],
                                if i == 0 { 0.0 } else { 1.0 },
                            ];
                            bodies_data.atmospheres[i] = self.atmospheres[i];
                            bodies_data.haze[i] = self.haze[i];
                            // Planets (slots 1..8): orientation = lean by the axial tilt, then turn on the spin axis
                            if i >= 1 && i <= 8 {
                                let data = &BODIES[i - 1];
                                // Turns done so far: days elapsed (sim_time is in years) / length of one day, times one full turn
                                let angle = ((self.sim_time * 365.25) / data.day) * TAU;
                                let q = DQuat::from_rotation_x(data.tilt.to_radians())
                                    * DQuat::from_rotation_z(angle);
                                bodies_data.spins[i] = q.as_quat().to_array();
                            }
                        }

                        // Moons on rails, in slots 9..15 (position from body_pos, relative to the camera)
                        for (m, moon) in MOONS.iter().enumerate() {
                            let slot = 1 + BODIES.len() + m;
                            let pos = Self::body_pos(&self.bodies, self.sim_time, slot) - eye;

                            // Tidal locking: the moon turns once per orbit, so its near side (map centre, local +X)
                            // always faces the planet, which is half a turn (π) from the moon's orbit angle
                            let angle = TAU * self.sim_time / moon.period;
                            let q = DQuat::from_rotation_z(angle + PI);

                            bodies_data.bodies[slot] =
                                [pos.x as f32, pos.y as f32, pos.z as f32, moon.radius as f32];
                            bodies_data.colours[slot] =
                                [moon.colour[0], moon.colour[1], moon.colour[2], 1.0];
                            bodies_data.atmospheres[slot] = [
                                moon.atmosphere[0],
                                moon.atmosphere[1],
                                moon.atmosphere[2],
                                moon.atmosphere[3],
                            ];
                            bodies_data.haze[slot] =
                                [moon.haze[0], moon.haze[1], moon.haze[2], moon.haze[3]];
                            bodies_data.spins[slot] = q.as_quat().to_array();
                        }

                        // Eclipse culling: for each body i, the bodies j close enough to the line i → Sun
                        // to hide part of the Sun (bitmask). The shader only checks those.
                        let sun_pos = Vec3::new(
                            bodies_data.bodies[0][0],
                            bodies_data.bodies[0][1],
                            bodies_data.bodies[0][2],
                        );
                        let sun_radius = bodies_data.bodies[0][3];

                        for i in 1..16 {
                            let pos_i = Vec3::new(
                                bodies_data.bodies[i][0],
                                bodies_data.bodies[i][1],
                                bodies_data.bodies[i][2],
                            );
                            let radius_i = bodies_data.bodies[i][3];
                            if radius_i == 0.0 {
                                continue;
                            }
                            // The whole body, atmosphere included (factor 0 = no atmosphere → just the body)
                            let outer_i = radius_i * bodies_data.atmospheres[i][3].max(1.0);

                            let to_sun = sun_pos - pos_i;
                            let sun_dist = to_sun.length();
                            let sun_dir = to_sun / sun_dist;

                            let mut mask = 0u32;
                            for j in 1..16 {
                                let radius_j = bodies_data.bodies[j][3];
                                if j == i || radius_j == 0.0 {
                                    continue;
                                }
                                let pos_j = Vec3::new(
                                    bodies_data.bodies[j][0],
                                    bodies_data.bodies[j][1],
                                    bodies_data.bodies[j][2],
                                );
                                let d = pos_j - pos_i;

                                // Q1 + Q2: in front of i, towards the Sun, and closer than the Sun
                                let along = d.dot(sun_dir);
                                if along <= 0.0 || along > sun_dist {
                                    continue;
                                }
                                // Q3: inside the tube (it widens a little: the Sun is a disc, not a point)
                                let perp = (d - sun_dir * along).length();
                                let reach = radius_j + outer_i + along * sun_radius / sun_dist;
                                if perp < reach {
                                    mask |= 1 << j;
                                }
                            }
                            bodies_data.blockers[i][0] = mask;
                        }

                        let stale = renderer
                            .draw_frame(
                                // Mesh planets, or none (the ray pass draws them)
                                if self.show_meshes { &pushes } else { &[] },
                                &ray_push,
                                self.retro,
                                if self.half_res { 0.75 } else { 1.0 },
                                &bodies_data,
                                &egui_triangles,
                                pixels_per_point,
                            )
                            .unwrap();

                        // The swapchain no longer matches the window (driver said OUT_OF_DATE / SUBOPTIMAL): rebuild it
                        if stale {
                            if let Some(window) = &self.window {
                                renderer.recreate_swapchain(window).unwrap();
                            }
                        }
                    }
                }

                // Ask for the next frame: this keeps the loop going
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            // Left button: start / stop dragging
            WindowEvent::MouseInput { state, button, .. } => match button {
                MouseButton::Left => self.dragging = state == ElementState::Pressed,
                MouseButton::Right => self.panning = state == ElementState::Pressed,
                _ => (),
            },
            // Mouse moved: while dragging, rotate by the movement since the last event
            WindowEvent::CursorMoved { position, .. } => {
                if self.dragging {
                    self.camera.rotate(
                        (position.x - self.last_cursor.0) as f32,
                        (position.y - self.last_cursor.1) as f32,
                    );
                }
                if self.panning {
                    self.camera.pan(
                        (position.x - self.last_cursor.0) as f64,
                        (position.y - self.last_cursor.1) as f64,
                    );
                }
                // Always remember the position, otherwise the next drag would jump
                self.last_cursor = (position.x, position.y);
            }
            // Scroll: zoom in / out
            WindowEvent::MouseWheel { delta, .. } => {
                // Mouse wheels count in "lines", trackpads in pixels: bring both to the same scale
                let amount = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f64 * 0.05,
                };

                self.camera.zoom(amount);
            }
            // Window resized: rebuild the images that depend on its size (not when minimized: size 0)
            WindowEvent::Resized(size) => match (size.width, size.height) {
                (0, _) | (_, 0) => (),
                (_, _) => {
                    if let (Some(renderer), Some(window)) = (&mut self.renderer, &self.window) {
                        renderer.recreate_swapchain(window).unwrap();
                    }
                }
            },
            // Ignore every other event
            _ => {}
        }
    }
}

impl App {
    /// Creates the app with its starting bodies and camera.
    /// The window and the renderer come later, in `resumed`.
    pub fn new() -> Self {
        Self {
            window: None,
            // The Sun first (body 0 = the light source), then each planet on a circular orbit
            bodies: std::iter::once(Body::new(DVec3::ZERO, DVec3::ZERO, SUN_MASS, SUN_RADIUS))
                .chain(BODIES.iter().map(|p| {
                    Body::new(
                        DVec3::new(p.distance, 0.0, 0.0),
                        DVec3::new(0.0, orbit_speed(SUN_MASS, p.distance), 0.0),
                        p.mass,
                        p.radius,
                    )
                }))
                .collect(),
            colours: std::iter::once(SUN_COLOUR)
                .chain(BODIES.iter().map(|p| p.colour))
                .collect(),
            atmospheres: std::iter::once([0.0, 0.0, 0.0, 0.0])
                .chain(BODIES.iter().map(|p| p.atmosphere))
                .collect(),
            haze: std::iter::once([0.0, 0.0, 0.0, 0.0])
                .chain(BODIES.iter().map(|p| p.haze))
                .collect(),
            frame: 0,
            last_frame: Instant::now(),
            fps_frames: 0,
            fps_timer: 0.0,
            accumulator: 0.0,
            sim_time: 0.0,
            renderer: None,
            // Looking at the Sun from 14 units away, slightly from above
            camera: Camera::new(
                DVec3::new(1.0, 0.0, 0.0),
                -std::f32::consts::FRAC_PI_2,
                (3.0f32 / 5.0).asin(),
                1e-4,
                45f32.to_radians(),
            ),
            dragging: false,
            panning: false,
            last_cursor: (0.0, 0.0),
            sim_speed: 0.01,
            retro: false,
            half_res: false,
            show_meshes: false,
            focus: 3,
            modifiers: ModifiersState::empty(),
            flight: None,
            egui_ctx: egui::Context::default(),
            egui_state: None,
        }
    }

    /// World position of GPU slot `slot`: 0 = Sun, 1..8 = planets, 9..15 = moons (on rails).
    /// Takes the fields it needs instead of `&self`, so it can be called while `self.renderer` is borrowed.
    fn body_pos(bodies: &[Body], sim_time: f64, slot: usize) -> DVec3 {
        if slot < 1 + BODIES.len() {
            bodies[slot].pos()
        } else {
            let moon = &MOONS[slot - 1 - BODIES.len()];
            let planet = bodies[moon.parent].pos();
            let angle = TAU * sim_time / moon.period;
            let x = planet.x + moon.distance * angle.cos();
            let y = planet.y + moon.distance * angle.sin();
            DVec3::new(x, y, planet.z)
        }
    }

    /// Starts a camera flight from the focused body to body `to`, which becomes the focus.
    fn start_flight(&mut self, to: usize) {
        self.camera.reset();
        let from = self.focus;
        let from_distance = self.camera.distance();
        let to_distance = 5.0 * Self::body_radius(&self.bodies, to);
        let trip = (Self::body_pos(&self.bodies, self.sim_time, to)
            - Self::body_pos(&self.bodies, self.sim_time, from))
        .length();
        let peak = trip.max(from_distance).max(to_distance);
        self.focus = to;
        self.flight = Some(Flight {
            from_slot: from,
            from_distance,
            to_slot: to,
            to_distance,
            peak,
            elapsed: 0.0,
            // Time to zoom by a factor k at a constant rate: ln(k) / rate
            climb: (peak / from_distance).ln() / ZOOM_RATE,
            descent: (peak / to_distance).ln() / ZOOM_RATE,
        });
    }

    /// Real radius of GPU slot `slot` (same numbering as `body_pos`).
    fn body_radius(bodies: &[Body], slot: usize) -> f64 {
        if slot < 1 + BODIES.len() {
            bodies[slot].radius()
        } else {
            MOONS[slot - 1 - BODIES.len()].radius
        }
    }
}
