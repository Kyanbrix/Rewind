//! Colors, text, buttons and symbols shared by all screens.

use crate::{icon, model::State};
use egui::{
    Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Galley, Id, Label,
    Layout, Pos2, Rect, Response, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2, pos2, vec2,
};
use std::sync::Arc;

pub const INK: Color32 = Color32::from_rgb(0x16, 0x20, 0x2B);
pub const MUTED: Color32 = Color32::from_rgb(0x44, 0x51, 0x60);
pub const LINE: Color32 = Color32::from_rgb(0x6F, 0x7D, 0x8A);
pub const PALE: Color32 = Color32::from_rgb(0xE9, 0xEE, 0xF2);
pub const BLUE: Color32 = Color32::from_rgb(0x0A, 0x4F, 0x8F);
pub const RED: Color32 = Color32::from_rgb(0xB3, 0x20, 0x1F);
const AMBER: Color32 = Color32::from_rgb(0xFF, 0xC2, 0x0E);
const SLATE: Color32 = Color32::from_rgb(0x4A, 0x56, 0x63);
const FOCUS: Color32 = Color32::from_rgb(0x1B, 0x7F, 0xD9);

pub const MARGIN: f32 = 28.0;

pub fn style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    let files: [(&str, &'static [u8]); 2] = [
        (
            "regular",
            include_bytes!("../assets/AtkinsonHyperlegible-Regular.ttf"),
        ),
        (
            "bold",
            include_bytes!("../assets/AtkinsonHyperlegible-Bold.ttf"),
        ),
    ];
    for (name, bytes) in files {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    let mut regular = vec!["regular".to_owned()];
    let mut bold = vec!["bold".to_owned()];
    // Folder names and messages from Windows can use letters our font does not have.
    for path in [
        r"C:\Windows\Fonts\segoeui.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("system".into(), Arc::new(FontData::from_owned(bytes)));
            regular.push("system".into());
            bold.push("system".into());
            break;
        }
    }
    fonts
        .families
        .insert(FontFamily::Proportional, regular.clone());
    fonts.families.insert(FontFamily::Monospace, regular);
    fonts.families.insert(FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|style| {
        style.animation_time = 0.0;
        // A blinking cursor would wake the PC twice a second.
        style.visuals.text_cursor.blink = false;
        style.scroll_animation = egui::style::ScrollAnimation::none();
        style.interaction.selectable_labels = false;
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.scroll = egui::style::ScrollStyle {
            foreground_color: true,
            bar_width: 9.0,
            ..egui::style::ScrollStyle::solid()
        };
        style.spacing.icon_width = 20.0;
        style.spacing.icon_width_inner = 12.0;
        style.spacing.icon_spacing = 8.0;
        let visuals = &mut style.visuals;
        visuals.override_text_color = Some(INK);
        visuals.selection.bg_fill = Color32::from_rgb(0xB9, 0xD6, 0xF2);
        visuals.selection.stroke = Stroke::new(1.0, INK);
        visuals.text_edit_bg_color = Some(Color32::WHITE);
        let widgets = &mut visuals.widgets;
        for look in [
            &mut widgets.noninteractive,
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            look.bg_fill = Color32::WHITE;
            look.bg_stroke = Stroke::new(1.5, LINE);
            look.fg_stroke = Stroke::new(2.0, INK);
            look.corner_radius = CornerRadius::same(4);
            look.expansion = 0.0;
        }
    });
}

// Text

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn strong(text: &str, size: f32) -> RichText {
    let line = (size * 1.32).round();
    RichText::new(text)
        .font(bold(size))
        .line_height(Some(line))
        .color(INK)
}

pub fn regular(text: &str, size: f32) -> RichText {
    let line = (size * 1.35).round();
    RichText::new(text)
        .size(size)
        .line_height(Some(line))
        .color(INK)
}

pub fn text_block(ui: &mut Ui, text: RichText) {
    ui.add(Label::new(text).wrap());
}

pub fn heading(ui: &mut Ui, text: &str) {
    text_block(ui, strong(text, 21.0));
    ui.add_space(3.0);
}

/// Draws one line of bold text with its baseline at `at`, and makes it smaller if it is too wide.
/// Returns its width.
pub fn on_baseline(ui: &Ui, text: &str, size: f32, at: Pos2, width: f32, color: Color32) -> f32 {
    let lay = |size: f32| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), bold(size), color)
    };
    let mut galley = lay(size);
    if galley.size().x > width {
        galley = lay((size * width / galley.size().x).floor());
    }
    let top = at.y - baseline(&galley);
    let used = galley.size().x;
    ui.painter().galley(pos2(at.x, top), galley, color);
    used
}

pub fn baseline(galley: &Galley) -> f32 {
    let row = galley.rows.first();
    row.and_then(|row| row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y))
        .unwrap_or_default()
}

// Layout

pub fn inside<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layout = Layout::top_down(Align::Min);
    add(&mut ui.new_child(UiBuilder::new().max_rect(rect).layout(layout)))
}

/// A page that scrolls when the window is too small for it.
pub fn scrolling(ui: &mut Ui, area: Rect, add: impl FnOnce(&mut Ui)) {
    with_buttons(ui, area, 0.0, add, |_| {});
}

/// A page with a row of buttons right under it. When the window is too small, the page scrolls
/// and the buttons stay in view.
pub fn with_buttons(
    ui: &mut Ui,
    area: Rect,
    row_height: f32,
    add: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) {
    let margin = |top, bottom| egui::Margin {
        left: MARGIN as i8,
        right: MARGIN as i8,
        top,
        bottom,
    };
    let below = if row_height > 0.0 {
        row_height + 14.0
    } else {
        0.0
    };
    inside(ui, area, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height(area.height() - below)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(margin(18, 8))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.set_width(ui.available_width());
                        add(ui);
                    });
            });
        egui::Frame::new()
            .inner_margin(margin(2, 0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    buttons(ui);
                });
            });
    });
}

/// A page with its buttons in the footer, where they are always in view.
pub fn with_footer_buttons(
    ui: &mut Ui,
    area: Rect,
    footer: Rect,
    add: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) {
    scrolling(ui, area, add);
    let row = footer.shrink2(vec2(MARGIN, 0.0));
    let layout = Layout::left_to_right(Align::Center);
    let mut row = ui.new_child(UiBuilder::new().max_rect(row).layout(layout));
    row.spacing_mut().item_spacing.x = 14.0;
    buttons(&mut row);
}

/// A message with a thick bar on its left.
pub fn banner(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui)) {
    let margin = egui::Margin {
        left: 22,
        right: 16,
        top: 12,
        bottom: 12,
    };
    let frame = egui::Frame::new().fill(PALE).inner_margin(margin);
    let response = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    let mut bar = response.response.rect;
    bar.set_width(6.0);
    ui.painter().rect_filled(bar, 0, color);
}

// Buttons

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Main,
    Plain,
    Danger,
    Link,
}

pub struct Button<'a> {
    text: &'a str,
    look: Look,
    id: Option<Id>,
    size: Vec2,
    font: f32,
    symbol: Option<State>,
    spoken: Option<&'a str>,
}

impl<'a> Button<'a> {
    pub fn new(text: &'a str, look: Look) -> Self {
        let link = look == Look::Link;
        Self {
            text,
            look,
            id: None,
            size: vec2(0.0, if link { 30.0 } else { 43.0 }),
            font: if link { 16.0 } else { 17.0 },
            symbol: None,
            spoken: None,
        }
    }

    /// Needed when the text changes, or the keyboard focus would be lost.
    pub fn id(mut self, name: impl std::hash::Hash + std::fmt::Debug) -> Self {
        self.id = Some(Id::unique(("button", name)));
        self
    }

    /// At least this large.
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = vec2(width, height);
        self
    }

    pub fn font(mut self, size: f32) -> Self {
        self.font = size;
        self
    }

    pub fn symbol(mut self, symbol: Option<State>) -> Self {
        self.symbol = symbol;
        self
    }

    /// The name for screen readers, if the text alone is not clear.
    pub fn spoken(mut self, name: &'a str) -> Self {
        self.spoken = Some(name);
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        const SYMBOL: f32 = 22.0;
        const GAP: f32 = 9.0;
        let link = self.look == Look::Link;
        let font = if link {
            FontId::proportional(self.font)
        } else {
            bold(self.font)
        };
        let off = !ui.is_enabled();
        let color = match self.look {
            Look::Main | Look::Danger => Color32::WHITE,
            Look::Plain | Look::Link => INK,
        };
        let galley = ui
            .painter()
            .layout_no_wrap(self.text.to_owned(), font, color);
        let symbol = if self.symbol.is_some() {
            SYMBOL + GAP
        } else {
            0.0
        };
        let content = vec2(galley.size().x + symbol, galley.size().y);
        // A given width can be tight.
        let padding = match link {
            true => 0.0,
            false if self.size.x > 0.0 => 10.0,
            false => 18.0,
        };
        let size = vec2(content.x + 2.0 * padding, content.y).max(self.size);
        let (_, rect) = ui.allocate_space(size);
        let id = self.id.unwrap_or_else(|| Id::unique(("button", self.text)));
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| {
            let name = self.spoken.unwrap_or(self.text);
            egui::WidgetInfo::labeled(egui::Role::Button, !off, name)
        });

        let hot = response.hovered() && !off;
        let left = rect.center() - content / 2.0;
        let text_at = left + vec2(symbol, 0.0);
        let painter = ui.painter();
        let radius = CornerRadius::same(4);
        match self.look {
            Look::Main | Look::Danger => {
                let fill = match (self.look, off, hot) {
                    (_, true, _) => LINE,
                    (Look::Main, _, false) => INK,
                    (Look::Main, _, true) => SLATE,
                    (_, _, false) => RED,
                    (_, _, true) => Color32::from_rgb(0x86, 0x12, 0x12),
                };
                painter.rect_filled(rect, radius, fill);
            }
            Look::Plain => {
                let fill = if hot { PALE } else { Color32::WHITE };
                painter.rect(
                    rect,
                    radius,
                    fill,
                    Stroke::new(1.5, LINE),
                    StrokeKind::Inside,
                );
            }
            Look::Link => {
                let line = text_at.y + galley.size().y + 0.5;
                let width = if hot { 2.0 } else { 1.0 };
                painter.hline(rect.x_range(), line, Stroke::new(width, INK));
            }
        }
        if let Some(state) = self.symbol {
            let at = pos2(left.x, rect.center().y - SYMBOL / 2.0);
            draw_symbol(
                ui,
                state,
                Rect::from_min_size(at, Vec2::splat(SYMBOL)),
                color,
                INK,
            );
        }
        ui.painter().galley(text_at, galley, color);
        ring(ui, &response, rect);
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        response
    }
}

pub fn link(ui: &mut Ui, text: &str) -> bool {
    Button::new(text, Look::Link).show(ui).clicked()
}

/// Shows where the keyboard is.
pub fn ring(ui: &Ui, response: &Response, rect: Rect) {
    if response.gained_focus() {
        ui.scroll_to_rect(rect.expand(10.0), None);
    }
    if response.has_focus() {
        let stroke = Stroke::new(3.0, FOCUS);
        ui.painter()
            .rect_stroke(rect.expand(2.5), 6, stroke, StrokeKind::Outside);
    }
}

// The state

/// Background and text color of the band and the chip.
pub fn colors(state: State) -> (Color32, Color32) {
    match state {
        State::Frozen => (BLUE, Color32::WHITE),
        State::Thawed => (AMBER, INK),
        State::Problem | State::Unprotected => (RED, Color32::WHITE),
        _ => (SLATE, Color32::WHITE),
    }
}

/// A state in a small colored box.
pub struct Chip {
    word: Arc<Galley>,
    state: State,
}

impl Chip {
    const SYMBOL: f32 = 20.0;
    pub const HEIGHT: f32 = 32.0;

    pub fn new(ui: &Ui, state: State, word: &str) -> Self {
        let ink = colors(state).1;
        let word = ui.painter().layout_no_wrap(word.into(), bold(17.0), ink);
        Self { word, state }
    }

    pub fn width(&self) -> f32 {
        8.0 + Self::SYMBOL + 6.0 + self.word.size().x + 11.0
    }

    pub fn paint(self, ui: &Ui, left: f32, middle: f32) {
        let (color, ink) = colors(self.state);
        let corner = pos2(left, middle - Self::HEIGHT / 2.0);
        let area = Rect::from_min_size(corner, vec2(self.width(), Self::HEIGHT));
        ui.painter().rect_filled(area, 4, color);
        let symbol = pos2(left + 8.0, middle - Self::SYMBOL / 2.0);
        let symbol = Rect::from_min_size(symbol, Vec2::splat(Self::SYMBOL));
        draw_symbol(ui, self.state, symbol, ink, color);
        let word = pos2(symbol.right() + 6.0, middle - self.word.size().y / 2.0);
        ui.painter().galley(word, self.word, ink);
    }
}

/// Slanted bars. Only THAWED has them, so that it differs from FROZEN without color too.
pub fn stripes(ui: &Ui, area: Rect) {
    const BAR: f32 = 20.0;
    let painter = ui.painter().with_clip_rect(area);
    let mut left = area.left() - 2.0 * BAR;
    while left < area.right() {
        let lean = area.height();
        let bar = vec![
            pos2(left + lean, area.top()),
            pos2(left + lean + BAR, area.top()),
            pos2(left + BAR, area.bottom()),
            pos2(left, area.bottom()),
        ];
        painter.add(Shape::convex_polygon(bar, INK, Stroke::NONE));
        left += 2.0 * BAR;
    }
}

/// `back` is the color behind the symbol, for the parts that are cut out.
pub fn draw_symbol(ui: &Ui, state: State, area: Rect, ink: Color32, back: Color32) {
    let painter = ui.painter();
    let size = area.width();
    let at = |x: f32, y: f32| area.min + vec2(x, y) * size;
    let line = |points: Vec<Pos2>, width: f32, color: Color32| {
        painter.add(Shape::line(points, Stroke::new(width * size, color)));
    };
    let arc = |centre: Pos2, radius: f32, from: f32, to: f32| -> Vec<Pos2> {
        const STEPS: usize = 48;
        let point = |i| {
            let angle = from + (to - from) * i as f32 / STEPS as f32;
            centre + vec2(angle.cos(), angle.sin()) * radius * size
        };
        (0..=STEPS).map(point).collect()
    };
    match state {
        State::Frozen => {
            for (a, b, width) in icon::flake(0.10, true) {
                let ends = [at(a.0, a.1), at(b.0, b.1)];
                line(ends.to_vec(), width, ink);
                for end in ends {
                    painter.circle_filled(end, width * size / 2.0, ink);
                }
            }
        }
        State::Thawed => {
            let up = -std::f32::consts::FRAC_PI_2;
            let half = icon::drop_angle();
            let centre = at(icon::DROP_CENTRE.0, icon::DROP_CENTRE.1);
            let mut outline = vec![at(0.5, icon::DROP_TIP)];
            let round = std::f32::consts::TAU + up - half;
            outline.extend(arc(centre, icon::DROP_RADIUS, up + half, round));
            painter.add(Shape::convex_polygon(outline, ink, Stroke::NONE));
        }
        State::NotSetUp | State::Unfinished => {
            painter.circle_stroke(at(0.5, 0.5), 0.39 * size, Stroke::new(0.11 * size, ink));
            line(vec![at(0.27, 0.5), at(0.73, 0.5)], 0.11, ink);
        }
        State::Original => {
            let screen = Rect::from_min_max(at(0.08, 0.16), at(0.92, 0.72));
            let edge = Stroke::new(0.08 * size, ink);
            painter.rect_stroke(screen, size * 0.05, edge, StrokeKind::Inside);
            line(vec![at(0.5, 0.72), at(0.5, 0.86)], 0.12, ink);
            line(vec![at(0.28, 0.88), at(0.72, 0.88)], 0.08, ink);
        }
        State::Problem | State::Unprotected => {
            let corners = vec![at(0.5, 0.08), at(0.97, 0.92), at(0.03, 0.92)];
            painter.add(Shape::convex_polygon(
                corners,
                ink,
                Stroke::new(0.05 * size, ink),
            ));
            line(vec![at(0.5, 0.36), at(0.5, 0.63)], 0.1, back);
            painter.circle_filled(at(0.5, 0.77), size * 0.06, back);
        }
        State::Unknown => {
            painter.circle_filled(at(0.5, 0.5), size * 0.46, ink);
            let font = bold(size * 0.74);
            painter.text(at(0.5, 0.51), egui::Align2::CENTER_CENTER, "?", font, back);
        }
        State::Saving | State::Checking | State::GettingReady | State::Restarting => {
            let centre = at(0.5, 0.5);
            for turn in [0.0f32, 180.0] {
                let (from, to) = ((turn + 20.0).to_radians(), (turn + 145.0).to_radians());
                line(arc(centre, 0.36, from, to), 0.1, ink);
                let (sin, cos) = to.sin_cos();
                let (along, out) = (vec2(-sin, cos) * size, vec2(cos, sin) * size);
                let end = centre + out * 0.36;
                let head = vec![end + along * 0.22, end - out * 0.16, end + out * 0.16];
                painter.add(Shape::convex_polygon(head, ink, Stroke::NONE));
            }
        }
    }
}
