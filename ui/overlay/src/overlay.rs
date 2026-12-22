//! The overlay's state across frames, and the triangles it produces.
//!
//! Safe Rust throughout. It owns the egui context, turns the host's per frame snapshot of the
//! mouse into the events egui expects, and flattens egui's output into the flat buffers the C
//! header describes. The FFI layer above it does nothing but check pointers and copy.

use egui::{Event, PointerButton, Pos2, RawInput, ViewportId, epaint};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::abi::{
    RSF_OVERLAY_MOUSE_LEFT, RSF_OVERLAY_MOUSE_MIDDLE, RSF_OVERLAY_MOUSE_RIGHT, RsfOverlayDrawCall,
    RsfOverlayVertex,
};
use crate::model::{FrameInput, Intent, Stats, TextureUpdate};
use crate::panel::{self, Controls, HudDetail, Selection, View};

/// Largest texture side the overlay will ask egui for.
///
/// Chosen, not measured. The overlay never sees the device, so it cannot ask what the real limit
/// is; 2048 is egui's own default and is below the guaranteed minimum of every D3D11 feature level
/// the project targets. What this buys is one thing only: no texture handed to the renderer is
/// ever larger than this on either side. Beyond it egui does not shrink anything, it starts reusing
/// atlas space and rebuilds the atlas, which costs a whole-texture update and, briefly, wrong
/// glyphs. Read out of epaint's `TextureAtlas`, not observed here.
const MAX_TEXTURE_SIDE: usize = 2048;

static NEXT_SR_CHANGE: AtomicU32 = AtomicU32::new(1);

/// Reference display height for the scale heuristic below.
const REFERENCE_HEIGHT: f32 = 1080.0;

/// The overlay, across frames.
pub struct Overlay {
    context: egui::Context,
    selection: Selection,
    /// Open tab and the panel layout, which the host stores but never interprets.
    view: View,
    controls: Controls,
    performance: crate::performance::Meter,

    /// Monotonic seconds handed to egui for animation. Advanced by the host's delta, because the
    /// overlay has no business reading a clock on a render thread.
    time: f64,
    last_mouse: Option<[f32; 2]>,
    last_buttons: u32,
    /// Buttons egui has been told are down, which is not the same as the buttons the host reports
    /// while the panel is hidden and egui is not being run. See [`Overlay::raw_input`].
    told_egui_buttons: u32,
    was_visible: bool,

    /// Rebuilt every frame. The C side is handed pointers into these and the header promises they
    /// stay valid until the next frame call, which is exactly as long as they live here.
    vertices: Vec<RsfOverlayVertex>,
    indices: Vec<u32>,
    calls: Vec<RsfOverlayDrawCall>,

    /// Texture work from the last frame, drained by the two collection entry points. The pixels
    /// stay owned here until the next frame clears them, so a caller that reads them after the
    /// draw call it belongs to still reads live memory.
    texture_updates: Drain<TextureUpdate>,
    textures_to_free: Drain<u64>,
    /// Performance HUD text, rebuilt only when the rates or the generation state change.
    hud: panel::HudCache,
}

/// A list the host empties in batches: pushed during a frame, taken through a cursor afterwards.
struct Drain<T> {
    items: Vec<T>,
    taken: usize,
}

impl<T> Drain<T> {
    const fn new() -> Self {
        Self {
            items: Vec::new(),
            taken: 0,
        }
    }

    fn clear(&mut self) {
        self.items.clear();
        self.taken = 0;
    }

    fn push(&mut self, item: T) {
        self.items.push(item);
    }

    /// Up to `max` items that have not been taken yet.
    fn take(&mut self, max: usize) -> &[T] {
        let start = self.taken;
        let end = self.items.len().min(start.saturating_add(max));
        self.taken = end;
        &self.items[start..end]
    }
}

impl Default for Overlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay {
    /// Create an overlay with nothing selected and nothing drawn yet.
    #[must_use]
    pub fn new() -> Self {
        let context = egui::Context::default();

        // One layout pass per frame, always. egui otherwise runs a second pass over the same input
        // whenever something asks it to discard the first, which a Grid does the first time it is
        // shown. This runs on a game's render thread, where a predictable single layout is worth
        // more than a grid whose column widths are right one frame earlier, and it means the same
        // click is never presented to the widgets twice.
        context.options_mut(|options| {
            options.max_passes = std::num::NonZeroUsize::new(1).expect("1 is not zero");
            // A finger wobbles more than a mouse. A tap that moves less than this is still a tap;
            // anything further is a scroll drag.
            options.input_options.max_click_dist = 12.0;
        });
        context.all_styles_mut(|style| {
            style.visuals = egui::Visuals::dark();
            // A label that can be selected takes the tap meant for the row around it.
            style.interaction.selectable_labels = false;
            style.visuals.selection.bg_fill = egui::Color32::from_rgb(0x3d, 0x8f, 0xe6);
            style.visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(0x2e, 0x35, 0x40);
            style.visuals.widgets.inactive.fg_stroke.color = egui::Color32::WHITE;
            style.visuals.widgets.hovered.fg_stroke.color = egui::Color32::WHITE;
            style.visuals.widgets.active.fg_stroke.color = egui::Color32::WHITE;
            style.spacing.slider_rail_height = 8.0;
            style.spacing.scroll.bar_width = 8.0;
        });

        Self {
            context,
            selection: Selection::default(),
            view: View::default(),
            controls: Controls::default(),
            performance: crate::performance::Meter::default(),
            time: 0.0,
            last_mouse: None,
            last_buttons: 0,
            told_egui_buttons: 0,
            was_visible: false,
            vertices: Vec::new(),
            indices: Vec::new(),
            calls: Vec::new(),
            texture_updates: Drain::new(),
            textures_to_free: Drain::new(),
            hud: panel::HudCache::default(),
        }
    }

    /// Lay out one frame and report what the user asked for.
    ///
    /// Hiding the overlay skips the layout entirely but keeps reconciling the selection against
    /// the stats, so a change applied while it was hidden is not still shown as pending when it
    /// comes back.
    pub fn frame(&mut self, input: &FrameInput, stats: &Stats<'_>) -> Intent {
        self.vertices.clear();
        self.indices.clear();
        self.calls.clear();
        self.texture_updates.clear();
        self.textures_to_free.clear();

        self.selection.reconcile(stats);
        self.view.reconcile(stats);
        let preferences = self.view.preferences(stats);
        let rates = self.performance.sample(stats);
        if stats.show_performance_hud {
            let detail = preferences.detailed_hud.then(|| HudDetail::of(stats));
            self.hud.update(rates, &stats.generation, detail);
        }

        let mut intent = Intent {
            quality: self.selection.quality,
            enabled: self.selection.enabled,
            ui_preferences: preferences.to_bits(),
            ..Intent::default()
        };

        let display = [input.display[0] as f32, input.display[1] as f32];
        let scale = (pixels_per_point(display[1]) * preferences.size.factor()).clamp(0.5, 4.5);
        if !input.visible || display[0] <= 0.0 || display[1] <= 0.0 {
            // Still track the pointer while hidden, so a button pressed and released behind the
            // panel does not arrive as a click the moment it reappears.
            self.last_mouse = Some(input.mouse);
            self.last_buttons = input.mouse_buttons;
            self.was_visible = false;
            self.view.release();
            self.controls = Controls::default();
            let alpha = sanitise(input.startup_hint_alpha, 0.0).clamp(0.0, 1.0);
            if !input.visible
                && (alpha > 0.0 || stats.show_performance_hud)
                && display[0] > 0.0
                && display[1] > 0.0
            {
                let raw = base_raw_input(display, scale);
                // No pointer events, widgets or cursor while the hint is shown.
                let hud = &self.hud;
                let output = self.context.run_ui(raw, |ui| {
                    if alpha > 0.0 {
                        paint_startup_hint(ui.ctx(), alpha);
                    }
                    if stats.show_performance_hud {
                        panel::performance_hud(ui.ctx(), hud);
                    }
                });
                self.collect_textures(output.textures_delta);
                let primitives = self
                    .context
                    .tessellate(output.shapes, output.pixels_per_point);
                self.collect_primitives(&primitives, output.pixels_per_point, input.display);
            }
            return intent;
        }

        let (raw, pointer) = self.raw_input(input, display, scale);

        let frame = panel::Frame {
            selection: &self.selection,
            stats,
            rates,
            preferences,
        };
        let view = &mut self.view;
        let hud = &self.hud;
        let controls = &mut self.controls;
        *controls = Controls::default();
        let output = self.context.run_ui(raw, |ui| {
            panel::show(ui.ctx(), &frame, view, &mut intent, controls);
            if stats.show_performance_hud {
                panel::performance_hud(ui.ctx(), hud);
            }
            paint_cursor(ui.ctx(), pointer);
        });

        // Applied after the layout rather than during it, so every widget in the frame reads the
        // same selection: the one the frame started with. A switch that wrote back into that
        // state mid-layout would toggle twice if the layout ever ran twice over one set of events.
        if intent.quality_changed || intent.enabled_changed {
            intent.sr_change_id = NEXT_SR_CHANGE.fetch_add(1, Ordering::Relaxed);
        }
        self.selection.apply(&intent);
        self.view.apply(&intent);
        intent.quality = self.selection.quality;
        intent.enabled = self.selection.enabled;

        let pixels_per_point = output.pixels_per_point;
        self.collect_textures(output.textures_delta);

        let primitives = self.context.tessellate(output.shapes, pixels_per_point);
        self.collect_primitives(&primitives, pixels_per_point, input.display);

        self.was_visible = true;
        intent
    }

    /// The triangles for the last frame.
    #[must_use]
    pub fn vertices(&self) -> &[RsfOverlayVertex] {
        &self.vertices
    }

    /// The indices for the last frame. They are call-local: add a call's `vertex_offset`.
    #[must_use]
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// The draw calls for the last frame, in the order they must be drawn.
    #[must_use]
    pub fn draw_calls(&self) -> &[RsfOverlayDrawCall] {
        &self.calls
    }

    /// Where the panel's controls landed in the last frame. See [`Controls`].
    #[must_use]
    pub fn controls(&self) -> &Controls {
        &self.controls
    }

    /// Take up to `max` texture updates that have not been taken yet.
    ///
    /// Draining rather than repeating, so a caller with a small array can loop until it gets
    /// nothing back. The pixels stay owned by the overlay either way.
    pub fn drain_texture_updates(&mut self, max: usize) -> &[TextureUpdate] {
        self.texture_updates.take(max)
    }

    /// Take up to `max` ids of textures the overlay has finished with.
    pub fn drain_textures_to_free(&mut self, max: usize) -> &[u64] {
        self.textures_to_free.take(max)
    }

    /// Turn the host's snapshot of the mouse into the events egui expects.
    ///
    /// The header hands over a position and a button mask, not events, so the transitions have to
    /// be recovered by comparing against the previous frame.
    fn raw_input(&mut self, input: &FrameInput, display: [f32; 2], scale: f32) -> (RawInput, Pos2) {
        let points_per_pixel = 1.0 / scale;
        let mouse = [sanitise(input.mouse[0], 0.0), sanitise(input.mouse[1], 0.0)];
        let position = Pos2::new(mouse[0] * points_per_pixel, mouse[1] * points_per_pixel);

        let mut events = Vec::new();
        // A pointer that has not moved needs no event, except on the frame the panel reappears:
        // egui's idea of where the pointer is may be several frames stale by then.
        if self.last_mouse != Some(mouse) || !self.was_visible {
            events.push(Event::PointerMoved(position));
        }
        // Transitions are recovered against two histories, because they answer two questions. The
        // host's previous mask says whether the user pressed just now; what egui was last told says
        // whether egui is still holding something. They only differ across a spell of being hidden,
        // when the host keeps reporting and egui is not being run.
        let mut told = self.told_egui_buttons;
        for (mask, button) in [
            (RSF_OVERLAY_MOUSE_LEFT, PointerButton::Primary),
            (RSF_OVERLAY_MOUSE_RIGHT, PointerButton::Secondary),
            (RSF_OVERLAY_MOUSE_MIDDLE, PointerButton::Middle),
        ] {
            let was_down = self.last_buttons & mask != 0;
            let is_down = input.mouse_buttons & mask != 0;
            let egui_holds_it = told & mask != 0;
            // Press on an edge the panel was there to see. A button already down when the panel
            // reappears is not a press: the user was not aiming at a panel that was not drawn.
            let pressed = is_down && !was_down && !egui_holds_it;
            // Release whenever egui is holding a button the host says is up, which is what a
            // release that happened while the panel was hidden looks like from here. Without this
            // egui keeps the button down for good: widgets stay in their pressed state and a press
            // that landed on the window drags it as soon as the panel comes back. A late release
            // lands wherever the pointer is now, after the move event above, so it finishes the
            // click only if the pointer never moved while the panel was away.
            let released = !is_down && egui_holds_it;
            if pressed || released {
                events.push(Event::PointerButton {
                    pos: position,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                if pressed {
                    told |= mask;
                } else {
                    told &= !mask;
                }
            }
        }
        self.told_egui_buttons = told;

        let scroll = sanitise(input.scroll_delta, 0.0);
        if scroll != 0.0 {
            events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, scroll),
                // The header carries one wheel delta and no phase, which is what a mouse wheel
                // produces. egui asks for Move when the phase is unknown.
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
        }

        self.last_mouse = Some(mouse);
        self.last_buttons = input.mouse_buttons;

        // The header says a zero delta is survivable, and it is, but not for free: egui drives its
        // fade in from elapsed time, so a clock that never advances leaves the panel permanently
        // part way through appearing. A host that cannot tell us gets an assumed 60Hz rather than
        // a frozen one.
        let delta = sanitise(input.delta_seconds, 0.0).clamp(0.0, 1.0);
        let advance = if delta > 0.0 { delta } else { 1.0 / 60.0 };
        self.time += f64::from(advance);

        (
            RawInput {
                time: Some(self.time),
                predicted_dt: advance,
                events,
                focused: true,
                ..base_raw_input(display, scale)
            },
            position,
        )
    }

    fn collect_textures(&mut self, delta: epaint::textures::TexturesDelta) {
        for (id, patch) in delta.set {
            let epaint::ImageData::Color(image) = &patch.image;
            let [width, height] = image.size;
            let mut pixels = Vec::with_capacity(image.pixels.len() * 4);
            for pixel in &image.pixels {
                pixels.extend_from_slice(&pixel.to_array());
            }
            let [x, y] = patch.pos.unwrap_or([0, 0]);
            self.texture_updates.push(TextureUpdate {
                id: texture_id_to_u64(id),
                x: x as u32,
                y: y as u32,
                width: width as u32,
                height: height as u32,
                pixels,
                is_whole_texture: patch.pos.is_none(),
            });
        }
        for id in delta.free {
            self.textures_to_free.push(texture_id_to_u64(id));
        }
    }

    fn collect_primitives(
        &mut self,
        primitives: &[epaint::ClippedPrimitive],
        pixels_per_point: f32,
        display: [u32; 2],
    ) {
        for primitive in primitives {
            let epaint::Primitive::Mesh(mesh) = &primitive.primitive else {
                // The overlay never registers a paint callback, so this arm is unreachable in
                // practice. It is a skip rather than a panic because being wrong about that on a
                // render thread should cost a missing quad, not the game.
                continue;
            };
            if mesh.indices.is_empty() || mesh.vertices.is_empty() {
                continue;
            }
            let Some(clip) = scissor(primitive.clip_rect, pixels_per_point, display) else {
                continue;
            };
            let vertex_offset = self.vertices.len() as u32;
            let index_offset = self.indices.len() as u32;
            self.vertices
                .extend(mesh.vertices.iter().map(|vertex| RsfOverlayVertex {
                    // egui tessellates in points; the header asks for physical pixels.
                    x: vertex.pos.x * pixels_per_point,
                    y: vertex.pos.y * pixels_per_point,
                    u: vertex.uv.x,
                    v: vertex.uv.y,
                    color: u32::from_le_bytes(vertex.color.to_array()),
                }));
            self.indices.extend_from_slice(&mesh.indices);
            self.calls.push(RsfOverlayDrawCall {
                index_offset,
                index_count: mesh.indices.len() as u32,
                vertex_offset,
                clip_x: clip[0],
                clip_y: clip[1],
                clip_width: clip[2],
                clip_height: clip[3],
                texture_id: texture_id_to_u64(mesh.texture_id),
            });
        }
    }
}

/// The screen and texture limits every egui pass here starts from.
fn base_raw_input(display: [f32; 2], scale: f32) -> RawInput {
    let mut raw = RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(display[0] / scale, display[1] / scale),
        )),
        max_texture_side: Some(MAX_TEXTURE_SIDE),
        ..RawInput::default()
    };
    if let Some(viewport) = raw.viewports.get_mut(&ViewportId::ROOT) {
        viewport.native_pixels_per_point = Some(scale);
    }
    raw
}

fn paint_startup_hint(ctx: &egui::Context, alpha: f32) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("rsf_startup_hint"),
    ));
    // Touch first: handhelds rarely have a keyboard attached.
    let text = painter.layout_no_wrap(
        "ReScaleFrame is running. Three-finger tap or Insert for settings.".to_owned(),
        egui::FontId::proportional(16.0),
        egui::Color32::WHITE.gamma_multiply(alpha),
    );
    let screen = ctx.content_rect();
    let size = text.size() + egui::vec2(36.0, 20.0);
    let rect = egui::Rect::from_min_size(
        Pos2::new(
            screen.center().x - size.x / 2.0,
            screen.bottom() - size.y - 24.0,
        ),
        size,
    );
    painter.rect_filled(
        rect,
        size.y / 2.0,
        egui::Color32::from_rgba_unmultiplied(15, 17, 21, 235).gamma_multiply(alpha),
    );
    painter.galley(
        rect.min + egui::vec2(18.0, 10.0),
        text,
        egui::Color32::WHITE.gamma_multiply(alpha),
    );
}

/// Draw the panel pointer while the overlay owns cursor input.
fn paint_cursor(ctx: &egui::Context, position: Pos2) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("rsf_overlay_cursor"),
    ));
    // A convex triangle rather than the classic notched arrow: egui tessellates concave paths
    // poorly, and a shape that renders wrongly is worse than a plain one that renders.
    let points = vec![
        position,
        position + egui::vec2(0.0, 17.0),
        position + egui::vec2(12.0, 12.0),
    ];
    painter.add(egui::Shape::convex_polygon(
        points,
        egui::Color32::WHITE,
        egui::Stroke::new(1.0, egui::Color32::BLACK),
    ));
}

/// How large the panel should be drawn.
///
/// Chosen rather than measured, and the one number here that is pure taste: a panel laid out at
/// one point per pixel is unreadable on a 4K display, so it scales with the display height and
/// stops at 3x. There is no way to ask the host for a preferred scale in ABI version 1.
fn pixels_per_point(display_height: f32) -> f32 {
    (display_height / REFERENCE_HEIGHT).clamp(1.0, 3.0)
}

/// egui's texture ids as one number. The overlay registers no user textures, so this is the
/// managed id; the high bit keeps a user id from aliasing the font atlas should one appear.
fn texture_id_to_u64(id: epaint::TextureId) -> u64 {
    match id {
        epaint::TextureId::Managed(value) => value,
        epaint::TextureId::User(value) => value | 1 << 63,
    }
}

/// Turn egui's clip rectangle in points into a scissor rectangle in whole physical pixels.
///
/// Returns `None` for a rectangle with no area, which a renderer would otherwise turn into a
/// scissor that clips everything away.
fn scissor(clip: egui::Rect, pixels_per_point: f32, display: [u32; 2]) -> Option<[u32; 4]> {
    let width = display[0] as f32;
    let height = display[1] as f32;
    // Casting a float to an integer saturates in Rust, and NaN becomes zero, so a rectangle egui
    // could not compute becomes an empty one rather than a huge one.
    let min_x = (clip.min.x * pixels_per_point).round().clamp(0.0, width) as u32;
    let min_y = (clip.min.y * pixels_per_point).round().clamp(0.0, height) as u32;
    let max_x = (clip.max.x * pixels_per_point).round().clamp(0.0, width) as u32;
    let max_y = (clip.max.y * pixels_per_point).round().clamp(0.0, height) as u32;
    if max_x <= min_x || max_y <= min_y {
        return None;
    }
    Some([min_x, min_y, max_x - min_x, max_y - min_y])
}

/// Replace a value the host could not produce with one the overlay can lay out from.
///
/// A NaN mouse position propagates into egui's layout and comes back as NaN vertices, which is a
/// renderer's problem several thousand triangles later.
fn sanitise(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn performance_hud_draws_without_opening_the_interactive_panel() {
        let mut overlay = Overlay::new();
        let stats = Stats {
            show_performance_hud: true,
            ..Stats::default()
        };
        let input = FrameInput {
            visible: false,
            display: [1280, 720],
            ..FrameInput::default()
        };
        for _ in 0..3 {
            assert!(overlay.frame(&input, &stats).is_idle());
        }
        assert!(!overlay.vertices.is_empty());
        assert_eq!(overlay.controls, Controls::default());
        assert!(!overlay.was_visible);
    }
    use crate::model::{Quality, UiPreferences};
    use crate::panel::Tab;

    /// A display that maps points to pixels one to one, so a test can click a rectangle the panel
    /// reported without converting anything.
    const DISPLAY: [u32; 2] = [1280, 720];

    /// Open a tab directly. Tab switching itself is tested once, through the rail.
    fn on_tab(overlay: &mut Overlay, tab: Tab) {
        overlay.view.tab = tab;
    }

    fn visible_input() -> FrameInput {
        FrameInput {
            display: DISPLAY,
            ..FrameInput::default()
        }
    }

    fn stats_with_backend() -> Stats<'static> {
        Stats {
            backend_loaded: true,
            // DLSS, FSR2, FSR3, FSR4, XeSS and Spatial: a host that offers super resolution.
            backend_choices: 0x3e,
            ..Stats::default()
        }
    }

    /// Lay out a frame with the mouse parked away from everything.
    fn idle_frame(overlay: &mut Overlay, stats: &Stats<'_>) -> Intent {
        overlay.frame(
            &FrameInput {
                mouse: [1.0, 1.0],
                ..visible_input()
            },
            stats,
        )
    }

    /// Run the overlay until its layout has settled.
    ///
    /// egui lays a window out once invisibly to learn how big it is, so the first frame after the
    /// panel appears produces no triangles and control rectangles that are not final yet. That is
    /// egui's behaviour rather than this crate's, and it costs one frame of a game that is
    /// rendering continuously, but a test that clicks a rectangle has to wait for it.
    fn settle(overlay: &mut Overlay, stats: &Stats<'_>) {
        for _ in 0..3 {
            idle_frame(overlay, stats);
        }
    }

    /// Press and release over `target`, which is a rectangle the panel reported last frame.
    /// egui completes a click on the release, so this is two frames.
    fn click(overlay: &mut Overlay, stats: &Stats<'_>, target: egui::Rect) -> [Intent; 2] {
        let centre = target.center();
        let press = overlay.frame(
            &FrameInput {
                mouse: [centre.x, centre.y],
                mouse_buttons: RSF_OVERLAY_MOUSE_LEFT,
                ..visible_input()
            },
            stats,
        );
        let release = overlay.frame(
            &FrameInput {
                mouse: [centre.x, centre.y],
                mouse_buttons: 0,
                ..visible_input()
            },
            stats,
        );
        [press, release]
    }

    fn quality_rect(overlay: &Overlay, level: Quality) -> egui::Rect {
        let index = Quality::ALL
            .iter()
            .position(|candidate| *candidate == level)
            .expect("every level is in ALL");
        overlay.controls().quality[index].expect("the panel laid out its quality selector")
    }

    #[test]
    fn startup_hint_draws_without_opening_controls_or_accepting_clicks() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        let mut input = FrameInput {
            visible: false,
            startup_hint_alpha: 1.0,
            mouse_buttons: RSF_OVERLAY_MOUSE_LEFT,
            ..visible_input()
        };
        for _ in 0..3 {
            assert!(overlay.frame(&input, &stats).is_idle());
        }
        assert!(!overlay.draw_calls().is_empty());
        assert!(overlay.controls().enabled.is_none());
        input.startup_hint_alpha = 0.0;
        assert!(overlay.frame(&input, &stats).is_idle());
        assert!(overlay.draw_calls().is_empty());
    }

    #[test]
    fn a_backend_click_requests_once_and_keeps_the_effective_selection() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        settle(&mut overlay, &stats);
        let target = overlay.controls().backend[2].expect("FSR3 control was laid out");
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(!press.backend_changed);
        assert!(release.backend_changed);
        assert_eq!(release.backend, 3);
        assert!(!idle_frame(&mut overlay, &stats).backend_changed);
        stats.last_switch_result = -7;
        assert!(!idle_frame(&mut overlay, &stats).backend_changed);
        stats.backend = 3;
        stats.last_switch_result = 0;
        assert!(!idle_frame(&mut overlay, &stats).backend_changed);
    }

    #[test]
    fn generation_provider_selection_is_separate_and_persisted() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.backend = 1;
        stats.generation.requested_backend = 1;
        stats.generation.backend_choices = 0x3b;
        stats.generation.available = true;
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let target = overlay.controls().fg_backend[2].expect("FSR3 generation choice was laid out");
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(!press.fg_backend_changed);
        assert!(release.fg_backend_changed);
        assert_eq!(release.fg_backend, 3);
        assert!(!release.backend_changed);
        assert!(!release.fg_changed);
        stats.generation.requested_backend = 3;
        assert!(!idle_frame(&mut overlay, &stats).fg_backend_changed);
        assert_eq!(stats.generation.backend, 1);
        let off = overlay.controls().fg_backend[0].expect("Off generation choice was laid out");
        let [_, release] = click(&mut overlay, &stats, off);
        assert!(release.fg_backend_changed);
        assert_eq!(release.fg_backend, 0);
    }

    #[test]
    fn vrr_preset_sends_a_policy_instead_of_a_requested_multiplier() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.available = true;
        stats.generation.reflex_available = true;
        stats.generation.requested_mode = 1;
        stats.generation.requested_generated = 3;
        stats.generation.display_refresh_mhz = 120_000;
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let point = overlay
            .controls()
            .fg_enabled
            .expect("frame controls")
            .center();
        overlay.frame(
            &FrameInput {
                mouse: [point.x, point.y],
                scroll_delta: -600.0,
                ..visible_input()
            },
            &stats,
        );
        for _ in 0..30 {
            idle_frame(&mut overlay, &stats);
        }

        let target = overlay.controls().frame_limit_preset[3].expect("VRR preset");
        let [_, release] = click(&mut overlay, &stats, target);
        assert!(release.frame_limit_changed);
        assert_eq!(
            release.frame_limit_us,
            crate::abi::RSF_OVERLAY_FRAME_LIMIT_VRR
        );
    }

    #[test]
    fn automatic_fg_provider_keeps_the_resolved_provider_usable() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.backend = 1;
        stats.generation.requested_backend = 7;
        stats.generation.backend_choices = 0x3b | (1 << 7);
        stats.generation.available = true;
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);

        let enabled = overlay.controls().fg_enabled.expect("FG enable control");
        let [_, release] = click(&mut overlay, &stats, enabled);
        assert!(release.fg_changed);
        assert!(!release.fg_backend_changed);

        stats.generation.requested_backend = 1;
        settle(&mut overlay, &stats);
        let automatic = overlay.controls().fg_backend[5].expect("Auto provider");
        let [_, release] = click(&mut overlay, &stats, automatic);
        assert!(release.fg_backend_changed);
        assert_eq!(release.fg_backend, 7);
    }

    #[test]
    fn refused_quality_can_be_retried_and_other_receipts_are_ignored() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.enabled = true;
        settle(&mut overlay, &stats);

        let target = quality_rect(&overlay, Quality::Balanced);
        let [_, initial] = click(&mut overlay, &stats, target);
        assert_ne!(initial.sr_change_id, 0);
        stats.sr_change_id = initial.sr_change_id.wrapping_add(1);
        stats.sr_change_status = crate::abi::RSF_OVERLAY_SR_CHANGE_REFUSED;
        let [_, stale] = click(&mut overlay, &stats, target);
        assert!(!stale.quality_changed);

        stats.sr_change_id = initial.sr_change_id;
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::Balanced);
        let [_, retry] = click(&mut overlay, &stats, target);
        assert!(retry.quality_changed);
        assert_eq!(retry.quality, Quality::Balanced);
        assert_ne!(retry.sr_change_id, initial.sr_change_id);
    }

    #[test]
    fn ultra_quality_is_greyed_until_the_host_advertises_it() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.backend = 5;
        settle(&mut overlay, &stats);
        let greyed = overlay.controls().quality[5].expect("Ultra Quality is drawn, greyed");
        let [press, release] = click(&mut overlay, &stats, greyed);
        assert!(!press.quality_changed && !release.quality_changed);

        stats.sr_quality_choices |= 1 << Quality::UltraQuality.to_abi();
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::UltraQuality);
        let [_, release] = click(&mut overlay, &stats, target);
        assert!(release.quality_changed);
        assert_eq!(release.quality.to_abi(), 5);
    }

    #[test]
    fn refused_enable_edit_can_be_retried() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.enabled = true;
        settle(&mut overlay, &stats);
        let enabled = overlay.controls().enabled.expect("SR enable control");
        let [_, change] = click(&mut overlay, &stats, enabled);
        assert!(change.enabled_changed);
        assert!(!change.enabled);

        stats.sr_change_id = change.sr_change_id;
        stats.sr_change_status = crate::abi::RSF_OVERLAY_SR_CHANGE_REFUSED;
        settle(&mut overlay, &stats);
        let enabled = overlay.controls().enabled.expect("SR enable control");
        let [_, retry] = click(&mut overlay, &stats, enabled);
        assert!(retry.enabled_changed);
        assert!(!retry.enabled);
        assert_ne!(retry.sr_change_id, change.sr_change_id);
    }

    #[test]
    fn an_unimplemented_generation_provider_cannot_be_selected() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.backend_choices = 0x39; // Unity has no native DLSS-G presentation yet.
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let target = overlay.controls().fg_backend[1].expect("Disabled DLSS-G choice was laid out");
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(!press.fg_backend_changed);
        assert!(!release.fg_backend_changed);
    }

    #[test]
    fn unavailable_fsr4_generation_is_disabled_without_disabling_fsr3() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.backend_choices = 0x8000_002b;
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let target =
            overlay.controls().fg_backend[3].expect("Disabled FSR4 choice remains visible");
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(!press.fg_backend_changed);
        assert!(!release.fg_backend_changed);
        let available = overlay.controls().fg_backend[2].expect("FSR3 remains selectable");
        let [_, release] = click(&mut overlay, &stats, available);
        assert!(release.fg_backend_changed);
        assert_eq!(release.fg_backend, 3);
    }

    #[test]
    fn supported_mfg_multiplier_maps_to_generated_frames() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.available = true;
        stats.generation.backend = 5;
        stats.generation.requested_backend = 5;
        stats.generation.requested_mode = 1;
        stats.generation.requested_generated = 1;
        stats.generation.max_generated = 3;
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let four = overlay.controls().fg_multiplier[2].expect("4x exists for supported hardware");
        let [press, release] = click(&mut overlay, &stats, four);
        assert!(!press.fg_changed);
        assert!(release.fg_changed);
        assert_eq!(release.fg_generated, 3);
        assert_eq!(release.fg_mode, 1);
        stats.generation.max_generated = 1;
        idle_frame(&mut overlay, &stats);
        assert!(overlay.controls().fg_multiplier[0].is_some());
    }

    #[test]
    fn unlocked_rtx40_uses_the_existing_multiplier_control() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.available = true;
        stats.generation.backend = 1;
        stats.generation.requested_backend = 1;
        stats.generation.requested_mode = 1;
        stats.generation.requested_generated = 1;
        stats.generation.max_generated = 5;
        stats.generation.mfg_unlock_status = 1;
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let six = overlay.controls().fg_multiplier[4].expect("RTX 40 MFG offers 6x");
        let [_, chosen] = click(&mut overlay, &stats, six);
        assert!(chosen.fg_changed);
        assert_eq!(chosen.fg_generated, 5);
        assert!(!chosen.fg_backend_changed);
        // A refusal still leaves ordinary 2x available, with higher counts disabled.
        stats.generation.mfg_unlock_status = 2;
        stats.generation.max_generated = 1;
        settle(&mut overlay, &stats);
        assert!(
            overlay.controls().fg_multiplier[3].is_none(),
            "only 2x to 4x remain"
        );
        let four = overlay.controls().fg_multiplier[2].expect("Disabled 4x stays visible");
        let [press, release] = click(&mut overlay, &stats, four);
        assert!(!press.fg_changed && !release.fg_changed);
    }

    #[test]
    fn dlss_model_selection_is_independent_of_quality_and_disabled_for_other_backends() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.dlss_preset_available = true;
        settle(&mut overlay, &stats);
        let target = overlay.controls().dlss_preset[6].expect("Preset M is offered");
        let [_, chosen] = click(&mut overlay, &stats, target);
        assert!(chosen.dlss_preset_changed);
        assert_eq!(chosen.dlss_preset, 13);
        assert!(!chosen.quality_changed);
        assert!(!idle_frame(&mut overlay, &stats).dlss_preset_changed);
        stats.dlss_preset = 13;
        settle(&mut overlay, &stats);
        let target = overlay.controls().dlss_preset[0].expect("Default restores SDK choice");
        let [_, chosen] = click(&mut overlay, &stats, target);
        assert!(chosen.dlss_preset_changed);
        assert_eq!(chosen.dlss_preset, 0);
        stats.backend = 3;
        settle(&mut overlay, &stats);
        let target =
            overlay.controls().dlss_preset[4].expect("DLSS control stays visible but disabled");
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(!press.dlss_preset_changed && !release.dlss_preset_changed);
    }

    fn stats_with_rays() -> Stats<'static> {
        let mut stats = stats_with_backend();
        stats.rays = crate::model::RayStats {
            choices: 0b1111,
            offered: 0b0111,
            requested: 1,
            effective: 2,
            ..Default::default()
        };
        stats.rays.reasons[3] = Some("needs another card");
        stats
    }

    /// To the end of the open tab, where ray reconstruction is.
    fn scroll_down(overlay: &mut Overlay, stats: &Stats<'_>) {
        settle(overlay, stats);
        let centre = overlay.controls().sheet.expect("the sheet").center();
        for _ in 0..40 {
            overlay.frame(
                &FrameInput {
                    mouse: [centre.x, centre.y],
                    scroll_delta: -400.0,
                    ..visible_input()
                },
                stats,
            );
        }
        settle(overlay, stats);
    }

    #[test]
    fn a_game_without_traced_rays_has_no_ray_reconstruction_section() {
        let mut overlay = Overlay::new();
        settle(&mut overlay, &stats_with_backend());
        assert_eq!(overlay.controls().rays, [None; 4]);
        settle(&mut overlay, &stats_with_rays());
        assert!(overlay.controls().rays.iter().all(Option::is_some));
    }

    #[test]
    fn a_provider_this_card_cannot_run_is_shown_with_its_reason_and_cannot_be_chosen() {
        let mut overlay = Overlay::new();
        let stats = stats_with_rays();
        scroll_down(&mut overlay, &stats);
        let target = overlay.controls().rays[3].expect("shown all the same");
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(!press.rays_changed && !release.rays_changed);
        let target = overlay.controls().rays[0].expect("off");
        let [_, chosen] = click(&mut overlay, &stats, target);
        assert!(chosen.rays_changed && chosen.rays_choice == 0);
    }

    #[test]
    fn the_model_and_the_values_of_a_provider_are_edited_one_at_a_time() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_rays();
        stats.rays.options[0] = Some(crate::model::HostOption {
            label: "FSR: jitter",
            toggle: true,
            value: 0,
            range: [0, 1, 1],
            divisor: 1,
            restart: false,
        });
        scroll_down(&mut overlay, &stats);
        let target = overlay.controls().rays_preset[2].expect("model E");
        let [_, chosen] = click(&mut overlay, &stats, target);
        assert!(chosen.rays_preset_changed && chosen.rays_preset == 5);
        assert!(!chosen.rays_changed && !chosen.rays_option_changed);
        let target = overlay.controls().rays_option[0].expect("its value");
        let [_, chosen] = click(&mut overlay, &stats, target);
        assert!(chosen.rays_option_changed && chosen.rays_option_index == 0);
        assert_eq!(chosen.rays_option_value, 1);
    }

    #[test]
    fn a_click_on_a_quality_level_changes_the_intent_exactly_once() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);

        let target = quality_rect(&overlay, Quality::Balanced);
        let [press, release] = click(&mut overlay, &stats, target);
        let changes = [press, release]
            .iter()
            .filter(|intent| intent.quality_changed)
            .count();
        assert_eq!(changes, 1, "one click is one change");
        assert_eq!(release.quality, Quality::Balanced);

        // The runtime has not applied it yet, and the panel must not keep asking for it every
        // frame while it waits.
        for _ in 0..5 {
            let intent = idle_frame(&mut overlay, &stats);
            assert!(!intent.quality_changed);
            assert_eq!(intent.quality, Quality::Balanced);
        }
    }

    #[test]
    fn engine_owned_resolution_does_not_emit_quality_requests() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.sr_quality_locked = true;
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::Balanced);
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(!press.quality_changed && !release.quality_changed);
    }

    #[test]
    fn the_selection_survives_being_hidden() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::Performance);
        click(&mut overlay, &stats, target);

        for _ in 0..10 {
            let intent = overlay.frame(
                &FrameInput {
                    visible: false,
                    ..visible_input()
                },
                &stats,
            );
            assert_eq!(intent.quality, Quality::Performance);
            assert!(intent.is_idle());
            assert!(overlay.draw_calls().is_empty());
        }

        let intent = idle_frame(&mut overlay, &stats);
        assert_eq!(intent.quality, Quality::Performance);
        assert!(!intent.quality_changed);
        assert!(!overlay.draw_calls().is_empty(), "the panel came back");
    }

    #[test]
    fn a_click_on_the_enable_toggle_changes_the_intent_exactly_once() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);

        let target = overlay
            .controls()
            .enabled
            .expect("the panel laid out its enable toggle");
        let [press, release] = click(&mut overlay, &stats, target);
        let changes = [press, release]
            .iter()
            .filter(|intent| intent.enabled_changed)
            .count();
        assert_eq!(changes, 1);
        assert!(
            release.enabled,
            "the stats said disabled, so a click enables"
        );

        for _ in 0..5 {
            let intent = idle_frame(&mut overlay, &stats);
            assert!(!intent.enabled_changed);
            assert!(intent.enabled);
        }
    }

    #[test]
    fn a_preset_can_be_selected_before_enabling_dlss() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::UltraPerformance);
        let [press, release] = click(&mut overlay, &stats, target);
        assert_eq!(
            [press, release]
                .iter()
                .filter(|i| i.quality_changed)
                .count(),
            1
        );
        assert_eq!(release.quality, Quality::UltraPerformance);
        assert!(!release.enabled_changed);
    }

    #[test]
    fn missing_inputs_and_unknown_values_still_lay_out() {
        let mut overlay = Overlay::new();
        let mut stats = Stats {
            refusal_reason: Some("device does not support the backend"),
            backend_loaded: true,
            backend_choices: 0x3e,
            ..Stats::default()
        };
        // Nothing found, nothing decoded, no jitter, no sizes, and a quality level from a runtime
        // newer than this build.
        stats.quality_raw = 9;

        settle(&mut overlay, &stats);
        let intent = idle_frame(&mut overlay, &stats);
        assert!(intent.is_idle());
        assert!(!overlay.draw_calls().is_empty());
        assert!(
            overlay
                .vertices()
                .iter()
                .all(|vertex| vertex.x.is_finite() && vertex.y.is_finite())
        );
    }

    #[test]
    fn the_first_frame_produces_a_whole_font_atlas() {
        let mut overlay = Overlay::new();
        idle_frame(&mut overlay, &stats_with_backend());

        let updates = overlay.drain_texture_updates(16).to_vec();
        assert!(!updates.is_empty(), "the font atlas has to arrive somehow");
        for update in &updates {
            assert_eq!(
                update.pixels.len(),
                update.width as usize * update.height as usize * 4
            );
        }
        assert!(updates.iter().any(|update| update.is_whole_texture));
        // Drained, not repeated.
        assert!(overlay.drain_texture_updates(16).is_empty());
    }

    #[test]
    fn texture_updates_drain_in_batches() {
        let mut overlay = Overlay::new();
        idle_frame(&mut overlay, &stats_with_backend());

        let mut total = 0;
        loop {
            let batch = overlay.drain_texture_updates(1).len();
            if batch == 0 {
                break;
            }
            total += batch;
            assert_eq!(batch, 1);
        }
        assert!(total >= 1);
    }

    #[test]
    fn draw_calls_stay_inside_the_buffers_they_index() {
        let mut overlay = Overlay::new();
        settle(&mut overlay, &stats_with_backend());

        assert!(!overlay.draw_calls().is_empty());
        for call in overlay.draw_calls() {
            let start = call.index_offset as usize;
            let end = start + call.index_count as usize;
            assert!(end <= overlay.indices().len());
            for index in &overlay.indices()[start..end] {
                let vertex = call.vertex_offset as usize + *index as usize;
                assert!(vertex < overlay.vertices().len());
            }
            assert!(call.clip_x + call.clip_width <= DISPLAY[0]);
            assert!(call.clip_y + call.clip_height <= DISPLAY[1]);
            assert!(call.clip_width > 0 && call.clip_height > 0);
        }
    }

    #[test]
    fn a_zero_sized_display_draws_nothing_instead_of_panicking() {
        let mut overlay = Overlay::new();
        let intent = overlay.frame(
            &FrameInput {
                display: [0, 0],
                ..visible_input()
            },
            &stats_with_backend(),
        );
        assert!(intent.is_idle());
        assert!(overlay.draw_calls().is_empty());
    }

    #[test]
    fn a_nan_mouse_position_does_not_reach_the_vertices() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        overlay.frame(
            &FrameInput {
                mouse: [f32::NAN, f32::INFINITY],
                delta_seconds: f32::NAN,
                ..visible_input()
            },
            &stats,
        );
        assert!(
            overlay
                .vertices()
                .iter()
                .all(|vertex| vertex.x.is_finite() && vertex.y.is_finite())
        );
    }

    #[test]
    fn the_panel_follows_the_runtime_when_it_reports_a_different_level() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        idle_frame(&mut overlay, &stats);

        // Something other than this panel changed the level, so the panel shows what is in effect.
        stats.quality_raw = Quality::UltraPerformance.to_abi();
        let intent = idle_frame(&mut overlay, &stats);
        assert_eq!(intent.quality, Quality::UltraPerformance);
        assert!(!intent.quality_changed, "following is not asking");
    }

    #[test]
    fn a_request_stops_pending_once_the_runtime_reports_it() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::Quality);
        click(&mut overlay, &stats, target);

        stats.quality_raw = Quality::Quality.to_abi();
        let intent = idle_frame(&mut overlay, &stats);
        assert_eq!(intent.quality, Quality::Quality);

        // And a later change by something else is followed rather than fought over.
        stats.quality_raw = Quality::Native.to_abi();
        let intent = idle_frame(&mut overlay, &stats);
        assert_eq!(intent.quality, Quality::Native);
    }

    #[test]
    fn a_host_with_no_sr_choice_shows_every_upscaling_control_disabled() {
        let mut overlay = Overlay::new();
        let stats = Stats {
            backend_loaded: true,
            backend_choices: 0,
            ..Stats::default()
        };
        settle(&mut overlay, &stats);
        let controls = *overlay.controls();
        assert!(controls.enabled.is_some(), "the switch is drawn, greyed");
        assert!(controls.backend.iter().all(Option::is_some));
        assert!(controls.quality.iter().all(Option::is_some));
        // The rest of the panel still lays out, and no greyed control asks for anything.
        assert!(!overlay.draw_calls().is_empty());
        assert!(idle_frame(&mut overlay, &stats).is_idle());
        for target in [controls.enabled.unwrap(), controls.backend[0].unwrap()] {
            let [press, release] = click(&mut overlay, &stats, target);
            assert!(press.is_idle() && release.is_idle());
        }
        let target = quality_rect(&overlay, Quality::Balanced);
        let [press, release] = click(&mut overlay, &stats, target);
        assert!(press.is_idle() && release.is_idle());
    }

    #[test]
    fn auto_and_unserved_backends_are_drawn_greyed_with_a_reason() {
        let mut overlay = Overlay::new();
        // The panel of a game on an AMD GPU: DLSS, FSR1 and Auto are not served.
        let mut stats = Stats {
            backend_loaded: true,
            backend_choices: (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5),
            backend: 3,
            ..Stats::default()
        };
        settle(&mut overlay, &stats);
        let controls = *overlay.controls();
        assert!(
            controls.backend.iter().all(Option::is_some),
            "all seven backends are drawn, Auto and FSR1 included"
        );
        for index in [0, 5, 6] {
            let [press, release] = click(&mut overlay, &stats, controls.backend[index].unwrap());
            assert!(
                !press.backend_changed && !release.backend_changed,
                "{index}"
            );
        }
        let [_, release] = click(&mut overlay, &stats, controls.backend[1].unwrap());
        assert!(release.backend_changed);
        assert_eq!(release.backend, 2);
        // Auto becomes selectable as soon as the Runtime offers it.
        stats.backend_choices |= 1 << 7;
        settle(&mut overlay, &stats);
        let auto = overlay.controls().backend[6].unwrap();
        let [_, release] = click(&mut overlay, &stats, auto);
        assert!(release.backend_changed);
        assert_eq!(release.backend, 7);
        let reasons = crate::panel::sr_reason;
        assert!(reasons(1).contains("NVIDIA") && reasons(6).contains("engine"));
    }

    #[test]
    fn auto_generation_is_drawn_greyed_until_the_runtime_offers_it() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.backend_choices = 0x3b;
        stats.generation.available = true;
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let auto = overlay.controls().fg_backend[5].expect("Auto is drawn without being offered");
        let [press, release] = click(&mut overlay, &stats, auto);
        assert!(!press.fg_backend_changed && !release.fg_backend_changed);
        stats.generation.backend_choices |= 1 << 7;
        settle(&mut overlay, &stats);
        let auto = overlay.controls().fg_backend[5].unwrap();
        let [_, release] = click(&mut overlay, &stats, auto);
        assert!(release.fg_backend_changed);
        assert_eq!(release.fg_backend, 7);
        assert!(crate::panel::fg_reason(4).contains("RDNA 4"));
    }

    #[test]
    fn the_consumer_panel_has_only_enable_and_presets() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);
        assert!(overlay.controls().enabled.is_some());
        assert!(overlay.controls().quality.iter().all(Option::is_some));
        let intent = idle_frame(&mut overlay, &stats);
        assert!(intent.is_idle());
    }

    #[test]
    fn a_button_released_while_hidden_is_not_a_click_when_it_returns() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::Balanced);
        let centre = target.center();

        // Pressed over the control while hidden, released while hidden.
        for buttons in [RSF_OVERLAY_MOUSE_LEFT, 0] {
            overlay.frame(
                &FrameInput {
                    mouse: [centre.x, centre.y],
                    mouse_buttons: buttons,
                    visible: false,
                    ..visible_input()
                },
                &stats,
            );
        }

        let intent = overlay.frame(
            &FrameInput {
                mouse: [centre.x, centre.y],
                ..visible_input()
            },
            &stats,
        );
        assert!(intent.is_idle());
    }

    /// The other half of the case above: the press happened while the panel was visible, so egui
    /// saw it, and the release happened while it was hidden, so egui did not. egui is left holding
    /// a button nobody is pressing, which shows as widgets stuck in their pressed colour and, if
    /// the press landed on the window itself, a panel that follows the mouse the moment it returns.
    ///
    /// Asserted against egui's own pointer state rather than a symptom, because the symptom
    /// depends on where the press landed and the wrong state does not.
    #[test]
    fn a_press_the_panel_saw_is_released_even_if_it_was_hidden_for_it() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);
        let target = quality_rect(&overlay, Quality::Balanced);
        let centre = target.center();

        overlay.frame(
            &FrameInput {
                mouse: [centre.x, centre.y],
                mouse_buttons: RSF_OVERLAY_MOUSE_LEFT,
                ..visible_input()
            },
            &stats,
        );
        assert!(
            overlay.context.input(|input| input.pointer.primary_down()),
            "the press has to reach egui, or this test proves nothing"
        );

        // Hidden, and released out of sight.
        overlay.frame(
            &FrameInput {
                mouse: [centre.x, centre.y],
                mouse_buttons: RSF_OVERLAY_MOUSE_LEFT,
                visible: false,
                ..visible_input()
            },
            &stats,
        );
        overlay.frame(
            &FrameInput {
                mouse: [centre.x, centre.y],
                visible: false,
                ..visible_input()
            },
            &stats,
        );

        // Back, with the mouse somewhere else and no button held.
        overlay.frame(
            &FrameInput {
                mouse: [centre.x + 40.0, centre.y + 60.0],
                ..visible_input()
            },
            &stats,
        );
        assert!(
            !overlay.context.input(|input| input.pointer.primary_down()),
            "egui is still holding a button the host says is up"
        );
    }

    /// A host that always reports a zero frame time is allowed by the header, and it used to leave
    /// the panel stuck part way through egui's fade in, drawn at a fraction of its opacity for as
    /// long as the game ran. Driving it against a host with a working clock has to reach the same
    /// pixels.
    #[test]
    fn a_host_with_no_clock_still_gets_a_finished_panel() {
        let stats = stats_with_backend();
        let mut timed = Overlay::new();
        let mut untimed = Overlay::new();

        for _ in 0..10 {
            timed.frame(
                &FrameInput {
                    mouse: [1.0, 1.0],
                    ..visible_input()
                },
                &stats,
            );
            untimed.frame(
                &FrameInput {
                    mouse: [1.0, 1.0],
                    delta_seconds: 0.0,
                    ..visible_input()
                },
                &stats,
            );
        }

        assert!(!timed.vertices().is_empty());
        assert_eq!(timed.vertices(), untimed.vertices());
        assert_eq!(timed.draw_calls(), untimed.draw_calls());
    }

    #[test]
    fn the_scale_heuristic_stays_within_its_bounds() {
        assert_eq!(pixels_per_point(1080.0), 1.0);
        assert_eq!(pixels_per_point(720.0), 1.0);
        assert_eq!(pixels_per_point(2160.0), 2.0);
        assert_eq!(pixels_per_point(100_000.0), 3.0);
    }

    #[test]
    fn an_empty_scissor_is_dropped_rather_than_drawn() {
        let display = [100, 100];
        assert_eq!(
            scissor(
                egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(10.0, 10.0)),
                1.0,
                display
            ),
            Some([0, 0, 10, 10])
        );
        assert_eq!(
            scissor(
                egui::Rect::from_min_max(Pos2::new(5.0, 5.0), Pos2::new(5.0, 20.0)),
                1.0,
                display
            ),
            None
        );
        // Beyond the display, and inverted, both come back as nothing to draw.
        assert_eq!(
            scissor(
                egui::Rect::from_min_max(Pos2::new(200.0, 200.0), Pos2::new(300.0, 300.0)),
                1.0,
                display
            ),
            None
        );
        assert_eq!(
            scissor(
                egui::Rect::from_min_max(Pos2::new(f32::NAN, 0.0), Pos2::new(f32::NAN, 10.0)),
                1.0,
                display
            ),
            None
        );
    }
    #[test]
    fn sharpening_controls_follow_mode_and_backend() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        on_tab(&mut overlay, Tab::Sharpen);
        settle(&mut overlay, &stats);
        assert!(
            overlay.controls().tabs[Tab::Sharpen as usize].is_some(),
            "every game has the sharpening tab"
        );
        // Without a running upscaler the controls are drawn but greyed: a tap changes nothing.
        let rcas = overlay.controls().sharpening_mode[1].expect("RCAS is drawn, greyed");
        let [press, release] = click(&mut overlay, &stats, rcas);
        assert!(!press.sharpening_changed && !release.sharpening_changed);
        stats.sharpening_available = true;
        settle(&mut overlay, &stats);
        assert!(
            overlay
                .controls()
                .sharpening_mode
                .iter()
                .all(Option::is_some)
        );
        assert!(overlay.controls().sharpening_strength.is_none());
        let vendor = overlay.controls().sharpening_mode[4].unwrap();
        let [a, b] = click(&mut overlay, &stats, vendor);
        assert!(!a.sharpening_changed && !b.sharpening_changed);
        let rcas = overlay.controls().sharpening_mode[1].unwrap();
        let [_, chosen] = click(&mut overlay, &stats, rcas);
        assert!(chosen.sharpening_changed);
        assert_eq!(chosen.sharpening.mode, 1);
        stats.sharpening = chosen.sharpening;
        settle(&mut overlay, &stats);
        assert!(overlay.controls().sharpening_mas.is_some());
        assert!(overlay.controls().sharpening_contrast.is_some());
        assert!(overlay.controls().sharpening_depth.is_none());
        stats.sharpening.mode = 2;
        settle(&mut overlay, &stats);
        assert!(overlay.controls().sharpening_contrast.is_none());
        assert!(overlay.controls().sharpening_depth.is_some());
        stats.backend = 3;
        stats.sharpening.mode = 4;
        settle(&mut overlay, &stats);
        assert!(overlay.controls().sharpening_strength.is_some());
        assert!(overlay.controls().sharpening_mas.is_none());
        assert!(overlay.controls().sharpening_depth.is_none());
        assert!(overlay.controls().sharpening_debug.is_none());
    }
    #[test]
    fn sharpening_slider_applies_only_after_drag_ends() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.sharpening_available = true;
        stats.sharpening.mode = 1;
        on_tab(&mut overlay, Tab::Sharpen);
        settle(&mut overlay, &stats);
        let target = overlay.controls().sharpening_strength.unwrap();
        let start = target.left_center() + egui::vec2(30.0, 0.0);
        let end = start + egui::vec2(60.0, 0.0);
        let press = FrameInput {
            mouse: [start.x, start.y],
            mouse_buttons: crate::abi::RSF_OVERLAY_MOUSE_LEFT,
            ..FrameInput::default()
        };
        let moved = FrameInput {
            mouse: [end.x, end.y],
            ..press
        };
        let released = FrameInput {
            mouse_buttons: 0,
            ..moved
        };
        let first = overlay.frame(&press, &stats);
        // A click can apply once; a held moving drag must not emit intermediate settings.
        let dragged = overlay.frame(&moved, &stats);
        assert!(!dragged.sharpening_changed);
        let final_intent = overlay.frame(&released, &stats);
        assert!(final_intent.sharpening_changed || first.sharpening_changed);
        assert!(final_intent.sharpening_changed);
        assert_ne!(
            final_intent.sharpening.sharpness,
            stats.sharpening.sharpness
        );
    }

    #[test]
    fn the_rail_switches_tabs() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);
        assert!(
            overlay.controls().fg_backend[0].is_none(),
            "Frames is not open yet"
        );
        let frames = overlay.controls().tabs[Tab::Frames as usize].expect("Frames tab");
        let [_, release] = click(&mut overlay, &stats, frames);
        assert!(
            release.is_idle(),
            "switching tabs asks the host for nothing"
        );
        settle(&mut overlay, &stats);
        assert!(overlay.controls().fg_backend[0].is_some());
        assert!(overlay.controls().quality[0].is_none());
    }

    #[test]
    fn rail_scroll_reaches_adapter_and_display_tabs_at_largest_scale() {
        use crate::model::{HostOption, PanelSize};

        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.sharpening_available = true;
        stats.host_options[0] = Some(HostOption {
            label: "Adapter toggle",
            toggle: true,
            value: 0,
            range: [0, 1, 1],
            divisor: 1,
            restart: false,
        });
        stats.ui_preferences = UiPreferences {
            size: PanelSize::Larger,
            ..UiPreferences::default()
        }
        .to_bits();
        settle(&mut overlay, &stats);
        assert!(overlay.controls().tabs[Tab::Display as usize].is_none());
        let rail = overlay.controls().tabs[Tab::Frames as usize]
            .expect("Frames tab")
            .center()
            * 1.5;
        overlay.frame(
            &FrameInput {
                mouse: [rail.x, rail.y],
                scroll_delta: -600.0,
                ..visible_input()
            },
            &stats,
        );
        for _ in 0..30 {
            idle_frame(&mut overlay, &stats);
        }
        for tab in [Tab::Game, Tab::Display] {
            let target = overlay.controls().tabs[tab as usize]
                .expect("tab reached by scrolling")
                .center()
                * 1.5;
            for mouse_buttons in [RSF_OVERLAY_MOUSE_LEFT, 0] {
                overlay.frame(
                    &FrameInput {
                        mouse: [target.x, target.y],
                        mouse_buttons,
                        ..visible_input()
                    },
                    &stats,
                );
            }
            assert_eq!(overlay.view.tab, tab);
        }
    }

    #[test]
    fn every_control_is_a_touch_target() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.dlss_preset_available = true;
        stats.sharpening_available = true;
        stats.sharpening.mode = 1;
        stats.generation.available = true;
        stats.generation.reflex_available = true;
        stats.generation.backend_choices = 0x3b;
        stats.generation.max_generated = 3;
        for tab in [Tab::Upscale, Tab::Frames, Tab::Sharpen, Tab::Display] {
            on_tab(&mut overlay, tab);
            settle(&mut overlay, &stats);
            let c = *overlay.controls();
            let singles = [c.close, c.enabled, c.fg_enabled, c.sharpening_mas, c.hud];
            let rects = c
                .tabs
                .iter()
                .chain(&c.quality)
                .chain(&c.dlss_preset)
                .chain(&c.backend)
                .chain(&c.fg_backend)
                .chain(&c.fg_multiplier)
                .chain(&c.reflex)
                .chain(&c.frame_limit)
                .chain(&c.frame_limit_preset)
                .chain(&c.sharpening_mode)
                .chain(&c.hud_detail)
                .chain(&c.panel_size)
                .chain(&c.panel_side)
                .chain(&singles)
                .flatten()
                .collect::<Vec<_>>();
            assert!(rects.len() > 4, "{tab:?} laid out its controls");
            for rect in rects {
                assert!(
                    rect.width() >= 44.0 && rect.height() >= 44.0,
                    "{tab:?} has a {rect:?} target"
                );
            }
        }
    }

    #[test]
    fn the_close_button_and_a_tap_outside_close_the_panel() {
        let mut overlay = Overlay::new();
        let stats = stats_with_backend();
        settle(&mut overlay, &stats);
        let close = overlay.controls().close.expect("close button");
        let [press, release] = click(&mut overlay, &stats, close);
        assert!(!press.close_requested && release.close_requested);

        settle(&mut overlay, &stats);
        let sheet = overlay.controls().sheet.expect("sheet");
        let outside = egui::Rect::from_center_size(
            egui::pos2(sheet.right() + 100.0, sheet.center().y),
            egui::vec2(1.0, 1.0),
        );
        let [_, release] = click(&mut overlay, &stats, outside);
        assert!(release.close_requested);

        // A drag that starts inside and ends outside is a scroll, not a close.
        let inside = sheet.center();
        overlay.frame(
            &FrameInput {
                mouse: [inside.x, inside.y],
                mouse_buttons: RSF_OVERLAY_MOUSE_LEFT,
                ..visible_input()
            },
            &stats,
        );
        let release = overlay.frame(
            &FrameInput {
                mouse: [outside.center().x, outside.center().y],
                ..visible_input()
            },
            &stats,
        );
        assert!(!release.close_requested);
    }

    #[test]
    fn layout_preferences_apply_at_once_and_go_to_the_host() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        on_tab(&mut overlay, Tab::Display);
        settle(&mut overlay, &stats);
        let left = overlay.controls().sheet.expect("sheet");
        let right = overlay.controls().panel_side[1].expect("right side");
        let [_, release] = click(&mut overlay, &stats, right);
        assert!(release.ui_preferences_changed);
        let wanted = UiPreferences::from_bits(release.ui_preferences);
        assert!(wanted.right);

        // The host has not stored it yet; the panel moves anyway.
        settle(&mut overlay, &stats);
        let moved = overlay.controls().sheet.expect("sheet");
        assert!(moved.left() > left.left());
        assert!(idle_frame(&mut overlay, &stats).is_idle());

        // Once the host echoes it, the host's copy is used.
        stats.ui_preferences = release.ui_preferences;
        settle(&mut overlay, &stats);
        assert_eq!(overlay.controls().sheet, Some(moved));
    }

    #[test]
    fn a_held_step_button_repeats_and_applies_once_on_release() {
        let mut overlay = Overlay::new();
        let mut stats = stats_with_backend();
        stats.generation.reflex_available = true;
        // A host serving every provider: nothing greyed means no reason lines pushing the frame
        // limit below the 720 px display.
        stats.generation.backend_choices = 0x3b | (1 << 7);
        stats.generation.frame_limit_us = 25_000; // 40 fps
        on_tab(&mut overlay, Tab::Frames);
        settle(&mut overlay, &stats);
        let up = overlay.controls().frame_limit[1].expect("frame limit up");
        let held = FrameInput {
            mouse: [up.center().x, up.center().y],
            mouse_buttons: RSF_OVERLAY_MOUSE_LEFT,
            delta_seconds: 0.1,
            ..visible_input()
        };
        // One second held: the first step, then repeats after the delay.
        for _ in 0..10 {
            assert!(!overlay.frame(&held, &stats).frame_limit_changed);
        }
        let release = overlay.frame(
            &FrameInput {
                mouse_buttons: 0,
                ..held
            },
            &stats,
        );
        assert!(release.frame_limit_changed);
        let fps = 1.0e6 / f64::from(release.frame_limit_us);
        assert!(fps > 42.0, "held for repeats, got {fps}");

        // A single tap is one step.
        stats.generation.frame_limit_us = release.frame_limit_us;
        settle(&mut overlay, &stats);
        let down = overlay.controls().frame_limit[0].expect("frame limit down");
        let [_, release] = click(&mut overlay, &stats, down);
        let after = 1.0e6 / f64::from(release.frame_limit_us);
        assert!(
            (fps.round() - 1.0 - after).abs() < 0.05,
            "{fps} then {after}"
        );
    }
}
