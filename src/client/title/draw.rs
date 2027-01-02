use super::*;
use crate::room::TILE;
use crate::{
    pip_data::Align,
    vector::actor::{Frames, Motion},
};
use bevy::ecs::system::EntityCommands;
mod character;
mod dialogs;

/// Shared by the mirror, inventory, exhibit shelves and load page.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct PortraitView<'w, 's> {
    layout: Option<Res<'w, TitleData>>,
    motion: Res<'w, Motion>,
    frames: Frames<'w, 's>,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

impl PortraitView<'_, '_> {
    pub(crate) fn clear(&mut self) {
        self.frames.clear();
    }

    pub(crate) fn garment(&mut self, name: &str, scale: f32) -> (Handle<Image>, f32, f32) {
        use crate::vector::scene::{ActorStyle, BodyView};
        let density = scale * self.windows.single().map_or(1., Window::scale_factor);
        let style = ActorStyle {
            outfit: self.frames.outfit(Some(name)),
            view: BodyView::Stand,
            ..default()
        };
        let frame = self.frames.styled(
            self.motion.portrait,
            density.ceil().clamp(1., 8.) as u32,
            style,
        );
        let size = frame.size * TILE * 1.5;
        (frame.image.clone(), size.x, size.y)
    }

    pub(crate) fn outfit(
        &mut self,
        appearance: Appearance,
        outfit: Option<&str>,
        scale: f32,
    ) -> (Handle<Image>, Rect, f32) {
        let density = scale * self.windows.single().map_or(1., Window::scale_factor);
        let (image, rect) =
            self.frames
                .preview(self.motion.pip_portrait, appearance, outfit, density);
        (image, rect, self.motion.info_y)
    }

    // PipPageApp attaches the same dialVid symbol at (444,400) without
    // its background. All controls share the preview's registration point.
    pub(crate) fn draw_editor(
        &mut self,
        parent: &mut ChildSpawnerCommands,
        editor: &mut Editor,
        hover: Option<Control>,
        (font, art, language): (&UiFont, &Artwork, &Language),
        unit: f32,
        scale: f32,
    ) {
        let Some(data) = self.layout.as_deref() else {
            return;
        };
        let offset = vec2(165., 72.) + vec2(444., 400.) - vec2(640., 400.);
        let stage = Stage {
            scale: unit,
            offset: offset * unit,
            width: 1280.,
            height: 800.,
        };
        let mut canvas = Canvas {
            parent,
            data,
            stage,
            font,
            art,
            language,
            pixels_per_unit: self.windows.single().map_or(1., |w| {
                w.scale_factor() * crate::hud::scale_factor(w.size())
            }),
            editor_hover: hover,
            hits: Vec::new(),
        };
        canvas.editor(editor, true);
        let density = scale * self.windows.single().map_or(1., Window::scale_factor);
        canvas.draw_portrait(
            self.motion.editor_portrait,
            editor.draft,
            None,
            &mut self.frames,
            density,
        );
        editor.hits.clear();
        for (rect, target) in canvas.hits {
            if let Target::Edit(control) = target {
                editor.hits.push((
                    Rect::from_corners(rect.min + offset, rect.max + offset),
                    control,
                ));
            }
        }
        for rail in &mut editor.sliders {
            rail.min += offset;
            rail.max += offset;
        }
    }
}

const SLIDERS: [&str; 3] = ["dialVid_slRed", "dialVid_slGreen", "dialVid_slBlue"];
const GREEN: Color = Color::srgb_u8(0, 255, 153);
const YELLOW: Color = Color::srgb_u8(255, 255, 0);
pub(super) fn home_buttons(latest: Option<usize>) -> impl Iterator<Item = (&'static str, Target)> {
    let new = ("gui/newgame", Target::New);
    let (first, extra) = match latest {
        Some(i) => (("gui/contgame", Target::Slot(i)), Some(new)),
        None => (new, None),
    };
    [
        Some(first),
        Some(("gui/loadgame", Target::Load)),
        extra,
        Some(("gui/options", Target::Options)),
        Some(("gui/about", Target::About)),
    ]
    .into_iter()
    .flatten()
}

#[derive(Component)]
pub(super) struct Foreground;

pub(super) fn image(handle: Handle<Image>) -> ImageNode {
    ImageNode {
        image_mode: bevy::ui::widget::NodeImageMode::Stretch,
        ..ImageNode::new(handle)
    }
}

struct Canvas<'a, 'b> {
    parent: &'a mut ChildSpawnerCommands<'b>,
    data: &'a TitleData,
    stage: Stage,
    font: &'a UiFont,
    art: &'a Artwork,
    language: &'a Language,
    pixels_per_unit: f32,
    editor_hover: Option<Control>,
    hits: Vec<(Rect, Target)>,
}

fn rgb(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();
    Color::srgb_u8(r, g, b)
}

fn label_width(text: &str) -> f32 {
    // Lucida Console uses the same advance for Cyrillic and Latin.
    text.chars()
        .map(|c| match c {
            '\0'..='\x7f' | '\u{0400}'..='\u{04ff}' => 0.6,
            _ => 1.,
        })
        .sum()
}

fn fit(text: &str, width: f32, size: f32) -> f32 {
    size.min((width - 3.) / label_width(text).max(1.)).max(1.)
}

impl Canvas<'_, '_> {
    fn area(&self, key: &str) -> Rect {
        self.stage.area(key, self.data.layout[key])
    }
    fn field(&self, key: &str) -> Rect {
        self.stage.area(key, self.data.fields[key].rect)
    }
    fn hit(&mut self, r: Rect, target: Target) {
        self.hits.push((r, target));
    }
    fn picture(&mut self, key: &str, area: Rect) {
        self.parent.spawn((
            self.stage.node(area),
            image(self.art.load(format!("title/{key}"))),
        ));
    }
    fn art(&mut self, key: &str) {
        self.picture(key, self.area(key));
    }
    fn solid(&mut self, rect: Rect, color: Color) {
        self.parent
            .spawn((self.stage.node(rect), BackgroundColor(color)));
    }
    fn line(
        &mut self,
        area: Rect,
        text: &str,
        size: f32,
        color: Color,
        align: Justify,
    ) -> EntityCommands<'_> {
        let mut node = self.stage.node(area);
        node.overflow = Overflow::clip();
        self.parent.spawn((
            node,
            Text::new(text),
            bevy::text::FontHinting::Enabled,
            TextLayout::justify(align),
            self.font
                .text(UiFont::snap(size * self.stage.scale, self.pixels_per_unit)),
            TextColor(color),
        ))
    }
    fn label_at(&mut self, key: &str, area: Rect, text: &str, override_color: Option<Color>) {
        let f = &self.data.fields[key];
        let align = match f.align {
            Align::Left => Justify::Left,
            Align::Right => Justify::Right,
            Align::Center => Justify::Center,
        };
        let single = area.height() < f.size * 2.;
        let size = if single {
            fit(text, area.width(), f.size)
        } else {
            f.size
        };
        let mut rect = area;
        if single {
            rect.min.y += (f.size - size) * 0.5;
        }
        let [r, g, b] = f.rgb;
        let color = override_color.unwrap_or(Color::srgb_u8(r, g, b));
        let console = (key == "adv").then(|| {
            self.font
                .console(UiFont::snap(size * self.stage.scale, self.pixels_per_unit))
        });
        let mut label = self.line(rect, text, size, color, align);
        if let Some(font) = console {
            label.insert(font);
        }
    }
    fn label(&mut self, key: &str, text: &str) {
        self.label_at(key, self.field(key), text, None);
    }
    fn localized(&mut self, key: &str, id: &str) {
        self.label(key, tr(self.language, id));
    }
    fn button(&mut self, key: &str, id: &str, target: Target) {
        self.button_at(key, id, target, Vec2::ZERO);
    }
    fn button_at(&mut self, key: &str, id: &str, target: Target, offset: Vec2) {
        let area = self.area(key);
        let area = Rect::from_corners(area.min + offset, area.max + offset);
        self.picture(key, area);
        self.hit(area, target);
        // The embedded Pip-Buck editor keeps its own rollover style.
        // Title dialog controls use the original field color throughout.
        let tint = self
            .editor_hover
            .filter(|control| target == Target::Edit(*control))
            .map(|_| YELLOW);
        let field = self.field(key);
        self.label_at(
            key,
            Rect::from_corners(field.min + offset, field.max + offset),
            tr(self.language, id),
            tint,
        );
    }
    fn panel(&mut self, key: &str, title: &str, back: &str) {
        let area = self.area(key);
        self.picture("panel", area);
        self.hit(area, Target::Outside);
        self.localized(&format!("{key}_title"), title);
        self.button(&format!("{key}_butCancel"), back, Target::Back);
    }

    fn home(&mut self, t: &mut Title, fills: &mut Assets<FlashFill>, latest: Option<usize>) {
        // Keep the original row geometry. Only the first row is large.
        let rows = [
            "butContGame",
            "butLoadGame",
            "butNewGame",
            "butOpt",
            "butAbout",
        ];
        for (name, (id, target)) in rows.into_iter().zip(home_buttons(latest)) {
            let hovered = t.hover == target;
            // The background expands about its own registration point. Both
            // placements come from the symbol, including the shifted left edge.
            let active = format!("{name}_active");
            let background = self.area(if hovered { &active } else { name });
            // One full-width vector for both states. First hover must not
            // request a fresh canvas while the pointer is already over it.
            let fill = t.fills.entry((name, hovered)).or_insert_with(|| {
                fills.add(FlashFill {
                    image: self.art.load(format!("title/{active}")),
                    opacity: if hovered { 1.5 } else { 1. },
                })
            });
            self.parent
                .spawn((self.stage.node(background), MaterialNode(fill.clone())));
            self.hit(self.area(&format!("{name}_hit")).union(background), target);
            let text = tr(self.language, id);
            let field = &self.data.fields[name];
            let scale = field.size / self.data.fields["butContGame"].size;
            // DefineEditText includes a two-pixel gutter on each side.
            let bounds = self.field(name).inflate(-2. * scale);
            // Both txt (device fallback) and glow (embedded) carry the same filter.
            let halo = glow::spawn(self.parent, self.stage, name, bounds, scale);
            let mut label = self.parent.spawn((
                self.stage.node(bounds),
                Text::new(text),
                bevy::text::FontHinting::Enabled,
                TextLayout::no_wrap(),
                self.font.console(UiFont::snap(
                    fit(text, bounds.width(), field.size) * self.stage.scale,
                    self.pixels_per_unit,
                )),
                UiFont::DENSE,
                TextColor(Color::WHITE),
            ));
            label.insert(halo);
        }
        let anchor = self.area("lang");
        let field = self.field("lang");
        for (i, code) in LANGUAGES.into_iter().enumerate() {
            let target = Target::Language(code);
            let offset = Vec2::Y * (40. * (LANGUAGES.len() - 1 - i) as f32);
            let rect = Rect::from_corners(anchor.min - offset, anchor.max - offset);
            // butLang has a translucent plate underneath the text, a line
            // frame above it and a bottom gradient in the rollover state.
            let area = Rect::new(rect.min.x, rect.min.y - 1.6, rect.max.x, rect.max.y + 1.);
            self.parent.spawn((
                Node {
                    border: UiRect::all(px(1.)),
                    ..self.stage.node(area)
                },
                BorderColor::all(Color::srgba_u8(0, 255, 153, 86)),
                BackgroundColor(Color::srgba_u8(0, 0, 0, 168)),
            ));
            if t.hover == target {
                self.parent.spawn((
                    self.stage.node(area),
                    BackgroundGradient(vec![
                        LinearGradient::new(
                            LinearGradient::TO_BOTTOM,
                            vec![
                                ColorStop::percent(Color::srgba_u8(0, 0, 0, 130), 67.8),
                                ColorStop::percent(Color::srgb_u8(0, 109, 65), 100.),
                            ],
                        )
                        .into(),
                    ]),
                ));
            }
            self.hit(area, target);
            let bounds = Rect::from_center_size(area.center(), field.size());
            let halo = glow::spawn(self.parent, self.stage, code, bounds, 1.);
            let f = &self.data.fields["lang"];
            let text = tr(self.language, &format!("lang/{code}"));
            self.line(
                bounds,
                text,
                fit(text, bounds.width(), f.size),
                Color::WHITE,
                Justify::Center,
            )
            .insert(halo);
            // The authored scanlines multiply the plate and label. Tint the
            // mask to darken the letters without illuminating the black plate.
            let mut scan = image(self.art.load("title/lang"));
            scan.color = Color::srgba(0., 0.12, 0.07, 0.48);
            self.parent.spawn((self.stage.node(rect), scan));
        }
        self.label("version", crate::VERSION_LABEL);
        let mut line = self.field("info");
        let max = line.max.y;
        line.max.y = line.min.y + 21.;
        self.line(
            line,
            tr(self.language, "gui/inform"),
            15.,
            GREEN,
            Justify::Left,
        );
        for i in 0.. {
            line.min.y += 23.;
            line.max.y += 23.;
            let text = tr(self.language, &format!("link/{i}"));
            if line.max.y > max || text.is_empty() {
                break;
            }
            self.hit(line, Target::Link(i));
            let hover = t.hover == Target::Link(i);
            let mut link = self.line(
                line,
                text,
                fit(text, line.width(), 15.),
                rgb(0x66ff66),
                Justify::Left,
            );
            if hover {
                link.insert(bevy::text::Underline);
            }
        }
        for (key, text, index) in [
            ("link_l1", "foe.ucoz.org", 0),
            ("link_l2", "deviantart.com/empalu", 5),
        ] {
            self.label(key, text);
            self.hit(self.field(key), Target::Link(index));
        }
        let Some(id) = t.tips.get(t.advice) else {
            return;
        };
        let text = tr(self.language, &format!("advice/{id}"));
        let mut area = self.field("adv");
        let size = self.data.fields["adv"].size;
        let rows = text
            .lines()
            .map(|l| (label_width(l) * size / area.width()).ceil().max(1.))
            .sum::<f32>();
        area.min.y = area.min.y.max(area.max.y - (rows * 1.3 * size + 5.));
        self.label_at("adv", area, text, None);
        self.hit(area, Target::Advice);
    }
}

// Rebuild only when content or a target changes. Background animation and the
// editor preview do not force layout of unrelated HUD / Pip-Buck text.
pub(super) fn refresh(
    mut commands: Commands,
    title: Option<ResMut<Title>>,
    mut fills: ResMut<Assets<FlashFill>>,
    roots: Query<Entity, With<Foreground>>,
    window: Single<&Window, With<PrimaryWindow>>,
    (data, art, font, language): (Res<TitleData>, Res<Artwork>, Res<UiFont>, Res<Language>),
    (menu, motion, mut frames): (Res<Menu>, Res<Motion>, Frames),
) {
    let Some(mut title) = title else {
        frames.clear();
        for e in &roots {
            commands.entity(e).despawn();
        }
        return;
    };
    let t = &mut *title;
    let Some(real) = t.stage else { return };
    if !t.changed && !roots.is_empty() {
        return;
    }
    t.changed = false;
    let stage = real.ui(&window);
    for e in &roots {
        commands.entity(e).despawn();
    }
    commands
        .spawn((
            Foreground,
            GlobalZIndex(98),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.),
                height: percent(100.),
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_children(|parent| {
            let mut c = Canvas {
                parent,
                stage,
                art: &art,
                font: &font,
                language: &language,
                data: &data,
                pixels_per_unit: window.scale_factor() * crate::hud::scale_factor(window.size()),
                editor_hover: match t.hover {
                    Target::Edit(control @ Control::Preset(_)) => Some(control),
                    _ => None,
                },
                hits: Vec::new(),
            };
            if t.pending.is_none() || t.page == Page::Prologue {
                if t.page != Page::Prologue {
                    c.home(t, &mut fills, menu.saves.as_ref().and_then(|s| s.latest()));
                }
                if t.page != Page::Home {
                    c.hits.clear();
                }
                let density = real.scale * window.scale_factor();
                match t.page {
                    Page::Home | Page::Settings => {}
                    Page::Prologue => {
                        crate::client::show_together(c.parent);
                        let frame = c.area("prologue");
                        c.solid(Rect::new(0., 0., stage.width, stage.height), Color::BLACK);
                        c.picture("prologue", frame);
                        let field = &data.fields["prologue_text"];
                        let mut face =
                            font.text(UiFont::snap(field.size * stage.scale, c.pixels_per_unit));
                        face.style = bevy::text::FontStyle::Italic;
                        c.parent.spawn((
                            stage.node(c.field("prologue_text").inflate(-2.)),
                            Text::new(tr(&language, "gui/story")),
                            TextLayout::default(),
                            face,
                            UiFont::DENSE,
                            TextColor(Color::srgb_u8(0, 255, 153)),
                        ));
                        for (key, down) in [("prologue_down", true), ("prologue_up", false)] {
                            c.parent.spawn((
                                stage.node(c.area(key)),
                                image(art.load(format!("title/{key}"))),
                                StoryMouse(down),
                            ));
                        }
                    }
                    Page::New => c.setup(t),
                    Page::Load | Page::Hardcore => c.slots(t, menu.saves.as_ref()),
                    Page::Appearance => c.editor(&mut t.editor, false),
                    Page::About => c.about(t),
                }
                c.portrait(t, menu.saves.as_ref(), &mut frames, &motion, density);
            }
            if let Some(error) = t.error {
                let r = if t.page == Page::Load {
                    let hint = c.field("dialLoad_warn");
                    let file = c.area("dialLoad_butFile");
                    Rect::new(hint.min.x, hint.max.y, hint.max.x, file.min.y)
                } else {
                    Rect::new(335., 554., 735., 597.)
                };
                c.line(r, tr(&language, error), 16., YELLOW, Justify::Center);
            }
            t.hits = c.hits;
            t.point(t.cursor, &data);
        });
}

#[derive(Component)]
pub(super) struct StoryMouse(bool);

pub(super) fn story_mouse(time: Res<Time<Real>>, mut icons: Query<(&StoryMouse, &mut Visibility)>) {
    let down = time.elapsed_secs().fract() < 0.5;
    for (icon, mut visible) in &mut icons {
        visible.set_if_neq(if icon.0 == down {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}
