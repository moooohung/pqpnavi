//! Look of the window: the colours of Korean road signs on a plain ground, in a light and a dark set.

use std::f32::consts::TAU;
use std::sync::Arc;

use eframe::egui::style::ScrollStyle;
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Button, Checkbox, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Layout,
    Margin, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextStyle, TextWrapMode, Theme, Ui, Vec2,
    WidgetText, pos2, vec2,
};

pub const TITLE_SIZE: f32 = 17.0;
/// Height of the row that holds the main button.
pub const MAIN_HEIGHT: f32 = 48.0;
const RADIUS: CornerRadius = CornerRadius::same(6);

pub struct Palette {
    pub ground: Color32,
    pub surface: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    link: Color32,
    main: [Color32; 3],
    plain: [Color32; 3],
    plain_line: Color32,
    track: Color32,
}

const LIGHT: Palette = Palette {
    ground: Color32::from_rgb(243, 245, 248),
    surface: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(217, 223, 230),
    text: Color32::from_rgb(27, 35, 48),
    muted: Color32::from_rgb(84, 96, 112),
    good: Color32::from_rgb(14, 116, 66),
    warn: Color32::from_rgb(134, 84, 0),
    bad: Color32::from_rgb(179, 32, 32),
    link: Color32::from_rgb(11, 87, 181),
    main: [Color32::from_rgb(11, 87, 181), Color32::from_rgb(9, 75, 158), Color32::from_rgb(7, 62, 132)],
    plain: [Color32::from_rgb(255, 255, 255), Color32::from_rgb(235, 240, 246), Color32::from_rgb(221, 228, 237)],
    plain_line: Color32::from_rgb(176, 186, 198),
    track: Color32::from_rgb(214, 220, 228),
};

const DARK: Palette = Palette {
    ground: Color32::from_rgb(21, 25, 31),
    surface: Color32::from_rgb(30, 36, 44),
    line: Color32::from_rgb(50, 59, 71),
    text: Color32::from_rgb(232, 236, 242),
    muted: Color32::from_rgb(163, 174, 188),
    good: Color32::from_rgb(104, 207, 151),
    warn: Color32::from_rgb(236, 186, 88),
    bad: Color32::from_rgb(255, 154, 143),
    link: Color32::from_rgb(145, 188, 247),
    main: [Color32::from_rgb(40, 104, 192), Color32::from_rgb(52, 116, 206), Color32::from_rgb(32, 89, 168)],
    plain: [Color32::from_rgb(39, 47, 57), Color32::from_rgb(50, 60, 72), Color32::from_rgb(61, 72, 86)],
    plain_line: Color32::from_rgb(76, 89, 105),
    track: Color32::from_rgb(56, 66, 79),
};

const ROUTE_ORANGE: Color32 = Color32::from_rgb(240, 122, 19);

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

/// Both sets are installed; egui follows the system's light or dark setting.
pub fn install(ctx: &egui::Context) {
    install_korean_fonts(ctx);
    for (theme, p) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        ctx.style_mut_of(theme, |style| {
            style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
            style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
            style.text_styles.insert(TextStyle::Small, FontId::proportional(13.0));
            // Only scroll bars are animated; one that fades away after the window has grown looks like an error.
            style.animation_time = 0.0;
            style.spacing.item_spacing = vec2(8.0, 6.0);
            style.spacing.button_padding = vec2(12.0, 4.0);
            style.spacing.interact_size.y = 30.0;
            style.spacing.icon_width = 18.0;
            style.spacing.icon_width_inner = 9.0;
            style.spacing.icon_spacing = 8.0;

            let visuals = &mut style.visuals;
            visuals.panel_fill = p.ground;
            visuals.window_fill = p.surface;
            visuals.extreme_bg_color = p.surface;
            visuals.weak_text_color = Some(p.muted);
            visuals.selection.bg_fill = p.main[0].gamma_multiply(0.35);
            visuals.selection.stroke = Stroke::new(2.0, p.link);
            let widgets = &mut visuals.widgets;
            widgets.noninteractive.fg_stroke.color = p.text;
            widgets.noninteractive.bg_stroke.color = p.line;
            for (state, fill) in [
                (&mut widgets.inactive, 0),
                (&mut widgets.hovered, 1),
                (&mut widgets.active, 2),
                (&mut widgets.open, 1),
            ] {
                state.bg_fill = p.plain[fill];
                state.weak_bg_fill = p.plain[fill];
                state.bg_stroke = Stroke::new(1.0, p.plain_line);
                state.fg_stroke = Stroke::new(2.0, p.text);
                state.corner_radius = RADIUS;
            }
        });
    }
}

fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

fn install_korean_fonts(ctx: &egui::Context) {
    #[cfg(windows)]
    let (regular, heavy) =
        ([r"C:\Windows\Fonts\malgun.ttf", r"C:\Windows\Fonts\malgunsl.ttf"], [r"C:\Windows\Fonts\malgunbd.ttf"]);
    #[cfg(not(windows))]
    let (regular, heavy): ([&str; 0], [&str; 0]) = ([], []);

    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, paths: &[&str]| {
        let bytes = paths.iter().find_map(|path| std::fs::read(path).ok())?;
        fonts.font_data.insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
        Some(name.to_string())
    };
    let regular = add("malgun", &regular);
    let heavy = add("malgun-bold", &heavy);
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.splice(0..0, regular);
    let with_bold = heavy.into_iter().chain(proportional.iter().cloned()).collect();
    fonts.families.insert(bold(), with_bold);
    ctx.set_fonts(fonts);
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(TITLE_SIZE, bold())));
}

pub fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(15.0, bold())));
}

pub fn strong(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).font(FontId::new(14.0, bold())).color(color));
}

pub fn small(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).small().color(color));
}

/// A line with a folder in it, which may break anywhere: a path has no words to keep whole.
pub fn path(ui: &mut Ui, text: &str, color: Color32) {
    let mut job = LayoutJob::simple(text.to_string(), TextStyle::Small.resolve(ui.style()), color, 0.0);
    job.wrap.max_width = ui.available_width();
    job.wrap.break_anywhere = true;
    ui.label(job);
}

/// The panel that carries a state or a list.
pub fn card(ui: &Ui) -> Frame {
    let p = palette(ui);
    Frame::new().fill(p.surface).stroke(Stroke::new(1.0, p.line)).corner_radius(CornerRadius::same(8))
}

pub fn ground(ui: &Ui, margin: Margin) -> Frame {
    Frame::new().fill(palette(ui).ground).inner_margin(margin)
}

/// What scrolls as a whole when the window is too low for it; then a line marks where it is cut off.
pub fn page(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let style = ui.style().clone();
    visible_scroll_bar(ui);
    let page = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.set_style(style);
        content(ui);
    });
    if page.content_size.y > page.inner_rect.height() + 0.5 {
        let line = Stroke::new(1.0, palette(ui).line);
        ui.painter().hline(page.inner_rect.x_range(), page.inner_rect.bottom() - 0.5, line);
    }
}

/// A bar that is there whenever there is more to see, not only while it is pointed at.
fn visible_scroll_bar(ui: &mut Ui) {
    let p = palette(ui);
    ui.spacing_mut().scroll = ScrollStyle { foreground_color: true, ..ScrollStyle::solid() };
    ui.visuals_mut().extreme_bg_color = Color32::TRANSPARENT;
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.fg_stroke.color = p.plain_line;
    widgets.hovered.fg_stroke.color = p.muted;
    widgets.active.fg_stroke.color = p.muted;
}

/// A framed list that shows a scroll bar as soon as it holds more than fits into `max_height`.
pub fn list(ui: &mut Ui, id: &str, max_height: f32, shrink: bool, rows: impl FnOnce(&mut Ui)) {
    const EDGE: i8 = 3;
    card(ui).inner_margin(Margin::same(EDGE)).show(ui, |ui| {
        let style = ui.style().clone();
        visible_scroll_bar(ui);
        let height = max_height - 2.0 * f32::from(EDGE) - 2.0;
        egui::ScrollArea::vertical().id_salt(id).max_height(height).auto_shrink([false, shrink]).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(9, 4)).show(ui, |ui| {
                ui.set_style(style);
                ui.set_width(ui.available_width());
                rows(ui);
            });
        });
    });
}

/// A row with plain buttons at its right end and `content` in the room before them; the clicked button's index.
/// The buttons are laid out from left to right because the Tab key follows the order of layout.
pub fn row(ui: &mut Ui, buttons: &[(bool, &str)], content: impl FnOnce(&mut Ui)) -> Option<usize> {
    let gap = ui.spacing().item_spacing.x;
    let padding = 2.0 * ui.spacing().button_padding.x;
    let font = TextStyle::Button.resolve(ui.style());
    let widths: Vec<f32> = buttons
        .iter()
        .map(|(_, text)| {
            let galley = ui.painter().layout_no_wrap((*text).to_string(), font.clone(), Color32::PLACEHOLDER);
            (galley.size().x + padding).ceil()
        })
        .collect();
    let mut clicked = None;
    ui.horizontal(|ui| {
        let room = ui.available_width() - widths.iter().map(|width| width + gap).sum::<f32>();
        let size = vec2(room, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(room);
            content(ui);
        });
        for (index, ((enabled, text), width)) in buttons.iter().zip(&widths).enumerate() {
            if button(ui, *enabled, Kind::Plain, text, vec2(*width, 0.0)).clicked() {
                clicked = Some(index);
            }
        }
    });
    clicked
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one thing to do next.
    Main,
    Plain,
    /// Text only, flush with what stands beside it.
    Quiet,
}

pub fn button(ui: &mut Ui, enabled: bool, kind: Kind, text: &str, min_size: Vec2) -> Response {
    let p = palette(ui);
    let clear = Color32::TRANSPARENT;
    let (fills, line, ink) = match kind {
        Kind::Main => (p.main, clear, Color32::WHITE),
        Kind::Plain => (p.plain, p.plain_line, p.text),
        Kind::Quiet => ([clear; 3], clear, p.link),
    };
    let font = if kind == Kind::Main { FontId::new(TITLE_SIZE, bold()) } else { FontId::proportional(14.0) };
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            for (state, fill) in
                [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active].into_iter().zip(fills)
            {
                state.weak_bg_fill = fill;
                state.bg_stroke = Stroke::new(1.0, line);
                state.fg_stroke.color = ink;
            }
            if kind == Kind::Quiet {
                widgets.hovered.fg_stroke.color = p.text;
                widgets.active.fg_stroke.color = p.text;
                ui.spacing_mut().button_padding.x = 0.0;
            }
            let button = Button::new(RichText::new(text).font(font)).min_size(min_size).wrap_mode(TextWrapMode::Extend);
            ui.add_enabled(enabled, button)
        })
        .inner;
    focus_ring(ui, &response);
    response
}

/// A check box whose label belongs to its click area. `detail` follows the label in the muted colour.
pub fn check(ui: &mut Ui, enabled: bool, checked: &mut bool, label: &str, detail: &str) -> Response {
    let p = palette(ui);
    let response = ui
        .scope(|ui| {
            if *checked {
                let widgets = &mut ui.visuals_mut().widgets;
                for (state, fill) in
                    [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active].into_iter().zip(p.main)
                {
                    state.bg_fill = fill;
                    state.bg_stroke = Stroke::new(1.0, fill);
                    state.fg_stroke.color = Color32::WHITE;
                }
            }
            let text = RichText::new(label).color(p.text);
            let widget = if detail.is_empty() {
                Checkbox::new(checked, text)
            } else {
                Checkbox::new(checked, (text, RichText::new(detail).small().color(p.muted)))
            };
            ui.add_enabled(enabled, widget)
        })
        .inner;
    focus_ring(ui, &response);
    response
}

fn focus_ring(ui: &Ui, response: &Response) {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if response.has_focus() {
        let stroke = Stroke::new(2.0, palette(ui).text);
        ui.painter().rect_stroke(response.rect.expand(2.0), CornerRadius::same(8), stroke, StrokeKind::Outside);
    }
}

const SIGN_BLUE: Color32 = Color32::from_rgb(13, 86, 176);
/// Lines and widths of the arrow into a tray, on a sign 48 units wide.
const BRING: [(&[(f32, f32)], f32); 3] = [
    (&[(24.0, 12.0), (24.0, 27.0)], 4.0),
    (&[(17.5, 21.5), (24.0, 28.0), (30.5, 21.5)], 4.0),
    (&[(13.5, 29.0), (13.5, 35.0), (34.5, 35.0), (34.5, 29.0)], 3.5),
];

/// State signs, coloured as on the road: blue guides, yellow asks for care, green is through, red stops.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Bring,
    Busy,
    Ask,
    Wait,
    Done,
    Partial,
    Stopped,
    Error,
}

pub fn sign(ui: &mut Ui, sign: Sign, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let dark_ink = Color32::from_rgb(35, 27, 0);
    let (plate, ink) = match sign {
        Sign::Bring | Sign::Busy => (SIGN_BLUE, Color32::WHITE),
        Sign::Ask | Sign::Wait | Sign::Partial => (Color32::from_rgb(247, 183, 20), dark_ink),
        Sign::Done => (Color32::from_rgb(13, 122, 70), Color32::WHITE),
        Sign::Stopped => (Color32::from_rgb(94, 106, 122), Color32::WHITE),
        Sign::Error => (Color32::from_rgb(200, 28, 40), Color32::WHITE),
    };
    let unit = size / 48.0;
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * unit;
    painter.rect_filled(rect, 8.0 * unit, plate);
    painter.rect_stroke(
        rect.shrink(3.0 * unit),
        5.5 * unit,
        Stroke::new(1.5 * unit, ink.gamma_multiply(0.85)),
        StrokeKind::Inside,
    );
    let draw = |points: Vec<Pos2>, width: f32| {
        for end in [points[0], points[points.len() - 1]] {
            painter.circle_filled(end, width * unit / 2.0, ink);
        }
        painter.line(points, Stroke::new(width * unit, ink));
    };
    match sign {
        Sign::Bring => {
            for (points, width) in BRING {
                draw(points.iter().map(|&(x, y)| at(x, y)).collect(), width);
            }
        }
        Sign::Busy => {
            let start = ui.input(|i| i.time * 0.8).fract() as f32 * TAU;
            let radius = 11.0 * unit;
            painter.circle_stroke(rect.center(), radius, Stroke::new(3.5 * unit, ink.gamma_multiply(0.35)));
            let arc = (0..=24).map(|i| rect.center() + radius * Vec2::angled(start + i as f32 / 24.0 * TAU * 0.3));
            draw(arc.collect(), 3.5);
            ui.ctx().request_repaint();
        }
        Sign::Ask => {
            let font = FontId::new(29.0 * unit, bold());
            let galley = painter.layout_no_wrap("?".into(), font, ink);
            let offset = rect.center() - galley.mesh_bounds.center();
            painter.galley(offset.to_pos2(), galley, ink);
        }
        Sign::Wait => {
            painter.circle_stroke(rect.center(), 12.0 * unit, Stroke::new(3.5 * unit, ink));
            draw(vec![at(24.0, 17.5), at(24.0, 24.5), at(28.5, 27.5)], 3.0);
        }
        Sign::Done => draw(vec![at(14.5, 25.0), at(21.0, 31.5), at(33.5, 17.0)], 4.5),
        Sign::Partial | Sign::Error => {
            draw(vec![at(24.0, 13.5), at(24.0, 26.5)], 4.5);
            painter.circle_filled(at(24.0, 34.0), 2.8 * unit, ink);
        }
        Sign::Stopped => {
            painter.rect_filled(Rect::from_center_size(rect.center(), Vec2::splat(14.0 * unit)), 2.0 * unit, ink);
        }
    }
}

/// The idle sign as the icon of the window and its taskbar button.
pub fn window_icon() -> egui::IconData {
    const SIZE: usize = 64;
    let pixel = 48.0 / SIZE as f32;
    let cover = |distance: f32| (0.5 - distance / pixel).clamp(0.0, 1.0);
    let plate = |p: Pos2, inset: f32, radius: f32| {
        let q = (p - pos2(24.0, 24.0)).abs() - Vec2::splat(24.0 - inset - radius);
        q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - radius
    };
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for index in 0..SIZE * SIZE {
        let p = pos2((index % SIZE) as f32 + 0.5, (index / SIZE) as f32 + 0.5) * pixel;
        let border = plate(p, 3.75, 4.75).abs() - 0.75;
        let strokes = BRING.iter().flat_map(|(points, width)| {
            points.windows(2).map(move |ends| {
                let (a, b) = (Pos2::from(ends[0]), Pos2::from(ends[1]));
                let along = ((p - a).dot(b - a) / (b - a).length_sq()).clamp(0.0, 1.0);
                (p - (a + (b - a) * along)).length() - width / 2.0
            })
        });
        let ink = cover(strokes.fold(border, f32::min));
        let color = SIGN_BLUE.lerp_to_gamma(Color32::WHITE, ink);
        let alpha = (cover(plate(p, 0.0, 8.0)) * 255.0).round() as u8;
        rgba.extend([color.r(), color.g(), color.b(), alpha]);
    }
    egui::IconData { rgba, width: SIZE as u32, height: SIZE as u32 }
}

/// The way travelled so far. With `under_way` the first unfinished segment is lit up and dimmed.
pub fn route(ui: &mut Ui, size: Vec2, segments: usize, travelled: f32, under_way: bool) {
    const GAP: f32 = 5.0;
    const THICKNESS: f32 = 8.0;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let track = palette(ui).track;
    let width = (rect.width() - GAP * (segments - 1) as f32) / segments as f32;
    for segment in 0..segments {
        let left = rect.left() + segment as f32 * (width + GAP);
        let bar = Rect::from_min_size(pos2(left, rect.center().y - THICKNESS / 2.0), vec2(width, THICKNESS));
        let part = (travelled - segment as f32).clamp(0.0, 1.0);
        ui.painter().rect_filled(bar, THICKNESS / 2.0, track);
        if part > 0.0 {
            let done = bar.with_max_x(bar.left() + (width * part).max(THICKNESS));
            ui.painter().rect_filled(done, THICKNESS / 2.0, ROUTE_ORANGE);
        }
        if under_way && part == 0.0 && segment as f32 <= travelled {
            let wave = ui.input(|i| (i.time * TAU as f64 / 1.6).sin()) as f32;
            ui.painter().rect_filled(bar, THICKNESS / 2.0, ROUTE_ORANGE.gamma_multiply(0.5 + 0.2 * wave));
        }
    }
}

/// Text that keeps to one line and shows the rest when it is pointed at.
pub fn one_line(ui: &mut Ui, text: impl Into<WidgetText>) {
    ui.add(egui::Label::new(text).truncate());
}
