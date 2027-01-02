use super::*;
use crate::pip::stand::{Exhibit, PAGES, Stand};
use bevy::{
    asset::{AssetPath, embedded_asset, embedded_path},
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};

pub(crate) fn install(app: &mut App) {
    embedded_asset!(app, "stand.wgsl");
    app.add_plugins(UiMaterialPlugin::<Silhouette>::default());
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub(crate) struct Silhouette {
    #[texture(0)]
    #[sampler(1)]
    image: Handle<Image>,
    #[uniform(2)]
    widths: Vec4,
}

impl UiMaterial for Silhouette {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("stand.wgsl")).with_source("embedded"),
        )
    }
}

// Reuse the same materials while hovering and changing pages. Drop the
// references on close, so the stand need not retain all garment images.
#[derive(SystemParam)]
pub(in crate::pip) struct Outlines<'w, 's> {
    materials: ResMut<'w, Assets<Silhouette>>,
    handles: Local<'s, BTreeMap<Id, Handle<Silhouette>>>,
}

impl Outlines<'_, '_> {
    pub(super) fn clear(&mut self) {
        self.handles.clear();
    }
}

impl Canvas<'_, '_, '_, '_> {
    pub(super) fn stand(&mut self, c: &Content, m: &Menu, outlines: &mut Outlines) {
        let stand = &m.stand;
        self.art("stand", Vec2::ZERO);
        for page in 0..=PAGES {
            let by = Stand::tab_offset(page, self.data);
            self.art(
                if page == stand.page {
                    "stand_tab_active"
                } else {
                    "stand_tab"
                },
                by,
            );
            for i in 0.. {
                let key = format!("stand_icon{page}_{i}");
                if !self.data.layout.contains_key(&key) {
                    break;
                }
                self.art(&key, by);
            }
            let key = if page == 0 {
                "gui/close".to_owned()
            } else {
                format!("gui/stand{}", page - 1)
            };
            self.label("stand_tab", by, c.text(&key));
        }
        if stand.page <= 6 {
            self.art("stand_top", Vec2::ZERO);
            self.rich_label(
                c,
                "stand_top",
                if stand.page == 6 {
                    "pip/infostand2"
                } else {
                    "pip/infostand"
                },
            );
        }
        for item in &stand.exhibits {
            self.exhibit(c, item, stand.page, outlines);
        }
    }

    fn exhibit(&mut self, c: &Content, item: &Exhibit, page: u8, outlines: &mut Outlines) {
        let id = item.id;
        let def = c.catalog.get(id);
        let (image, w, h) = match &def.detail {
            Detail::Image {
                symbol,
                frame,
                scale,
            } => {
                let icon = &self.data.previews[&(symbol.to_string(), *frame)];
                (
                    self.server.load(format!("details/{}", icon.path)),
                    icon.width * scale,
                    icon.height * scale,
                )
            }
            Detail::Outfit => self.portraits.garment(&def.name, self.stage.scale),
            _ => return,
        };
        // Keep the item or garment above its shelf caption.
        let (height, baseline) = match page {
            6 => (84., 0.),
            7 | 8 => (135., 207.),
            9 => (195., 207.),
            _ => (60., 0.),
        };
        let factor = (150. / w).min(height / h).min(1.);
        let (w, h) = (w * factor, h * factor);
        let area = [-w * 0.5, baseline - h, w, h];
        if !item.owned {
            // A density change redraws a garment at a new size. Its
            // silhouette must sample that image with the new texel widths.
            if let Some(handle) = outlines.handles.get(&id)
                && outlines
                    .materials
                    .get(handle)
                    .is_some_and(|old| old.image != image)
            {
                outlines.handles.remove(&id);
            }
            let outline = outlines.handles.entry(id).or_insert_with(|| {
                let glow = if page <= 6 {
                    vec2(5. / w, 3. / h)
                } else {
                    Vec2::ZERO
                };
                outlines.materials.add(Silhouette {
                    image,
                    widths: vec4(1. / w, 1. / h, glow.x, glow.y),
                })
            });
            self.parent.spawn((
                self.stage.rect(area, item.origin),
                MaterialNode(outline.clone()),
            ));
            return;
        }
        let color = if item.hidden {
            Color::WHITE.with_alpha(0.5)
        } else {
            Color::WHITE
        };
        self.parent.spawn((
            self.stage.rect(area, item.origin),
            ImageNode {
                color,
                ..ImageNode::new(image)
            },
        ));
        if page <= 6 && c.catalog.find(Kind::Weapon, &def.name, 1).is_some() {
            let key = if def.variant == 0 {
                "stand_star1"
            } else {
                "stand_star2"
            };
            let dy = if page == 6 { -37. } else { 0. };
            self.art(key, item.origin + vec2(0., dy));
        }
        let label = if page <= 6 { "stand_name" } else { "stand_art" };
        let color = if def.variant == 0 { MINT } else { YELLOW };
        let color = if item.hidden {
            color.with_alpha(0.35)
        } else {
            color
        };
        self.colored(label, item.origin, c.name(detail_id(c, id)), color);
    }

    pub(super) fn stand_info(
        &mut self,
        c: &Content,
        item: &Exhibit,
        bag: &Inventory,
        stats: &Vitals,
    ) {
        let [_, _, width, _] = self.data.layout["stand_tip"];
        let title = &self.data.fields["stand_title"];
        let text = &self.data.fields["stand_info"];
        let mut at = item.origin
            + vec2(
                80.,
                if c.entry(item.id).kind != Kind::Weapon {
                    20.
                } else {
                    -50.
                },
            );
        // Keep the card clear of the hovered slot and grow toward the
        // longer edge of the viewport as localized paragraphs wrap.
        if at.x + width > self.stage.point(self.stage.size).x - 10. {
            at.x = item.origin.x - 80. - width;
        }
        let mut pane = Node {
            position_type: PositionType::Absolute,
            left: px(at.x * self.stage.unit),
            width: px(width * self.stage.unit),
            flex_direction: FlexDirection::Column,
            padding: UiRect::axes(
                px(text.rect[0] * self.stage.unit),
                px(title.rect[1] * self.stage.unit),
            ),
            row_gap: px((text.rect[1] - title.rect[1] - title.rect[3]) * self.stage.unit),
            ..default()
        };
        if at.y <= 400. {
            pane.top = px(at.y * self.stage.unit);
        } else {
            pane.bottom = px((800. - at.y - text.rect[1]).max(10.) * self.stage.unit);
        }
        let id = detail_id(c, item.id);
        let (intro, description) = Self::product_text(c, id, bag, stats, None);
        let font = self.font.text(text.size * self.stage.unit);
        let title_font = self.font.text(title.size * self.stage.unit);
        let background = self.server.load("pip/stand_tip");
        self.parent
            .spawn((pane, BackgroundColor(Color::BLACK)))
            .with_children(|parent| {
                parent.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(100.),
                        height: Val::Percent(100.),
                        left: px(0.),
                        top: px(0.),
                        ..default()
                    },
                    ImageNode {
                        image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                        ..ImageNode::new(background)
                    },
                ));
                parent.spawn((
                    Text::new(c.name(id)),
                    TextLayout::justify(Justify::Center),
                    title_font,
                    UiFont::DENSE,
                    TextColor(MINT),
                ));
                let mut body = parent.spawn((
                    Text::default(),
                    font.clone(),
                    UiFont::DENSE,
                    TextColor(MINT),
                ));
                for (value, color) in intro.into_iter().chain(description) {
                    body.with_child((
                        TextSpan::new(value),
                        font.clone(),
                        UiFont::DENSE,
                        TextColor(color),
                    ));
                }
            });
    }
}

// A learned spell uses its inventory item for the title and description,
// while the display still toggles the equipment instance.
fn detail_id(c: &Content, id: Id) -> Id {
    let def = c.catalog.get(id);
    if def.role == Role::Spell {
        c.catalog
            .find(Kind::Item, &def.name, 0)
            .expect("validated spell link")
    } else {
        id
    }
}
