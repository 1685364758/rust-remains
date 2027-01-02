//! PipPage uses fl.controls.ScrollBar for the list and the detail pane.
//! Its page step is 10 even though the list displays 18 rows.
use super::*;
use bevy::input::mouse::MouseButtonInput;

const PAGE: usize = 10;
const REPEAT_DELAY: f64 = 0.5;
const REPEAT_INTERVAL: f64 = 0.035;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Part {
    Up,
    Down,
    Track,
    Thumb,
}

#[derive(Default)]
pub(super) struct State {
    hover: Option<Part>,
    held: Option<Part>,
    anchor: f32,
    drag_y: Option<f32>,
    repeat_at: f64,
    changed: bool,
}

impl State {
    pub(super) fn grabbed(&self) -> bool {
        self.held.is_some()
    }

    fn cancel(&mut self) {
        if self.hover.is_some() || self.grabbed() {
            *self = Self {
                changed: true,
                ..default()
            };
        }
    }
}

#[derive(Default)]
pub(super) struct Detail {
    state: State,
    max: usize,
    offset: usize,
    // Changing rows resets the whole pane, including A -> B -> A within
    // one input batch. The final item can match while the scroll state differs.
    pub(super) rendered: bool,
}

impl Detail {
    pub(super) fn grabbed(&self) -> bool {
        self.state.grabbed()
    }
}

struct Bar {
    key: &'static str,
    area: Rect,
    track: Rect,
    thumb: Rect,
    grip: Vec2,
    max: usize,
    offset: usize,
}

struct Response {
    offset: usize,
    consumed: bool,
}

impl Bar {
    fn new(data: &PipData, key: &'static str, max: usize, offset: usize) -> Self {
        let [x, y, w, h] = data.layout[key];
        let arrow = data.layout["scroll_arrow"][3];
        let [_, _, gw, gh] = data.layout["scroll_grip"];
        let area = Rect::new(x, y, x + w, y + h);
        let track = Rect::new(x, y + arrow, x + w, y + h - arrow);
        let height = (track.height() * PAGE as f32 / (max + PAGE) as f32).max(13.);
        let top = track.min.y + (track.height() - height) * offset as f32 / max.max(1) as f32;
        Self {
            key,
            area,
            track,
            thumb: Rect::new(x, top, x + w, top + height),
            grip: vec2(gw, gh),
            max,
            offset,
        }
    }

    fn hit(&self, p: Vec2) -> Option<Part> {
        if !self.area.contains(p) {
            None
        } else if p.y < self.track.min.y {
            Some(Part::Up)
        } else if p.y >= self.track.max.y {
            Some(Part::Down)
        } else if self.thumb.contains(p) {
            Some(Part::Thumb)
        } else {
            Some(Part::Track)
        }
    }

    fn step(&self, part: Part, y: f32, count: usize) -> usize {
        match part {
            Part::Up => self.offset.saturating_sub(count),
            Part::Down => (self.offset + count).min(self.max),
            Part::Track => {
                let target = (y - self.track.min.y) / self.track.height() * self.max as f32;
                (target.round() as usize).clamp(
                    self.offset.saturating_sub(PAGE * count),
                    self.offset + PAGE * count,
                )
            }
            Part::Thumb => self.offset,
        }
    }

    fn input(
        &self,
        state: &mut State,
        cursor: Vec2,
        button: Option<&MouseButtonInput>,
        now: f64,
    ) -> Response {
        let before = (state.hover, state.held, state.drag_y);
        let mut offset = self.offset;
        state.hover = self.hit(cursor);
        let left = button.filter(|b| b.button == MouseButton::Left);
        let release = left.is_some_and(|b| !b.state.is_pressed());
        let mut consumed = release && state.grabbed();
        if left.is_some()
            && !release
            && let Some(part) = state.hover
        {
            consumed = true;
            state.held = Some(part);
            state.anchor = cursor.y - self.thumb.min.y;
            state.repeat_at = now + REPEAT_DELAY;
            offset = self.step(part, cursor.y, 1);
        } else if state.held == Some(Part::Thumb) {
            // Preserve the exact point grabbed on the thumb, even outside the bar.
            let travel = self.track.height() - self.thumb.height();
            let y = (cursor.y - state.anchor - self.track.min.y).clamp(0., travel);
            state.drag_y = Some(self.track.min.y + y);
            offset = (y / travel * self.max as f32).round() as usize;
        } else if state.held != state.hover {
            state.held = None;
        } else if let Some(part) = state.held
            && !release
            && now >= state.repeat_at
        {
            let count = 1 + ((now - state.repeat_at) / REPEAT_INTERVAL) as usize;
            state.repeat_at += count as f64 * REPEAT_INTERVAL;
            offset = self.step(part, cursor.y, count);
        }
        if release {
            state.held = None;
            state.drag_y = None;
        }
        state.changed |= offset != self.offset || before != (state.hover, state.held, state.drag_y);
        Response { offset, consumed }
    }

    fn draw(&self, state: &State, mut image: impl FnMut(&'static str, [f32; 4])) {
        let mut paint = |key, r: Rect| image(key, [r.min.x, r.min.y, r.width(), r.height()]);
        paint(self.key, self.area);
        let active = |part| state.held.or(state.hover) == Some(part);
        let start = self.area.min;
        let end = self.area.max;
        paint(
            if active(Part::Up) {
                "scroll_up"
            } else {
                "scroll_arrow"
            },
            Rect::new(start.x, start.y, end.x, self.track.min.y),
        );
        paint(
            if active(Part::Down) {
                "scroll_down"
            } else {
                "scroll_arrow"
            },
            Rect::new(start.x, self.track.max.y, end.x, end.y),
        );
        let top = state.drag_y.unwrap_or(self.thumb.min.y);
        let thumb = Rect::new(start.x, top, end.x, top + self.thumb.height());
        paint(
            if active(Part::Thumb) {
                "scroll_active"
            } else {
                "scroll_thumb"
            },
            thumb,
        );
        paint(
            "scroll_grip",
            Rect::from_center_size(thumb.center(), self.grip),
        );
    }
}

impl Menu {
    // The log can outgrow its viewport without rebuilding the page.
    pub(super) fn needs_list_rail(&self) -> bool {
        self.showing(Section::Log) || self.list_limit() > 0
    }

    pub(super) fn list_scrollable(&self) -> bool {
        !self.main_open()
            || self.showing(Section::Log)
            || self.showing(Section::Controls) && self.listening.is_none()
    }

    // Notices are recorded after the page has drawn. Follow the tail only
    // when the reader was already there, preserving older lines during review.
    pub(super) fn sync_history(&mut self, len: usize) {
        let at_end = self.offset == self.list_limit();
        self.log_len = len;
        let end = self.list_limit();
        self.offset = if at_end { end } else { self.offset.min(end) };
        self.scroll.changed = true;
    }

    // Moving a window through the same rows changes the thumb and the
    // hit under a stationary pointer, but leaves the page intact.
    fn scroll_to(&mut self, data: &PipData, offset: usize) {
        if self.offset != offset {
            let tip = self.control_tip();
            self.offset = offset;
            self.scroll.changed = true;
            self.point(data);
            // Key hints only exist while their action is visible.
            if self.control_tip() != tip {
                self.detail.rendered = false;
            }
        }
    }
}

pub(super) fn cancel(m: &mut Menu) {
    m.scroll.cancel();
    m.detail.state.cancel();
    m.journal.map.release();
}

pub(super) fn wheel(m: &mut Menu, data: &PipData, dy: f32) {
    let next = |offset: usize, max| {
        if dy > 0. {
            offset.saturating_sub(1)
        } else {
            (offset + 1).min(max)
        }
    };
    // PipPage.onMouseWheel1 delegates the right column to the description
    // only while that pane has more text than can be displayed.
    let field = match (m.showing(Section::Journal), m.journal.tab) {
        (true, journal::Tab::World) => "world_info",
        (true, _) => "journal_info",
        _ => "info",
    };
    if m.detail.max > 0 && m.cursor.is_some_and(|p| p.x > data.fields[field].rect[0]) {
        let offset = next(m.detail.offset, m.detail.max);
        m.detail.state.changed |= offset != m.detail.offset;
        m.detail.offset = offset;
    } else {
        m.scroll_to(data, next(m.offset, m.list_limit()));
    }
}

/// Called on button edges and once per menu frame. Repeats use the real clock
/// because opening the Pip-Buck pauses the simulation.
pub(super) fn input(
    m: &mut Menu,
    data: &PipData,
    button: Option<&MouseButtonInput>,
    now: f64,
) -> bool {
    let Some(cursor) = m
        .cursor
        .filter(|_| m.open && !m.unfocused && m.list_scrollable())
    else {
        cancel(m);
        return false;
    };
    let mut consumed = false;
    let grabbed = (m.scroll.grabbed(), m.detail.grabbed());
    let mut offset = m.offset;
    let max = m.list_limit();
    if max > 0 && !m.detail.grabbed() {
        let bar = Bar::new(data, Rail::List.key(m), max, m.offset);
        let change = bar.input(&mut m.scroll, cursor, button, now);
        consumed |= change.consumed;
        offset = change.offset;
    } else {
        m.scroll.cancel();
    }
    if m.detail.max > 0 && !m.scroll.grabbed() {
        let bar = Bar::new(data, Rail::Detail.key(m), m.detail.max, m.detail.offset);
        let change = bar.input(&mut m.detail.state, cursor, button, now);
        consumed |= change.consumed;
        m.detail.offset = change.offset;
    } else {
        m.detail.state.cancel();
    }
    if consumed {
        m.pressed = None;
    }
    if offset != m.offset {
        m.scroll_to(data, offset);
    } else if grabbed != (m.scroll.grabbed(), m.detail.grabbed()) {
        m.point(data);
    }
    consumed
}

#[derive(Component)]
pub(super) struct Pane(pub(super) f32);

#[derive(Component)]
pub(super) enum Rail {
    List,
    Detail,
}

impl Rail {
    fn key(&self, menu: &Menu) -> &'static str {
        match (menu.showing(Section::Journal), self) {
            (true, Self::List) => "journal_list",
            (true, Self::Detail) => "journal_text",
            (false, Self::List) => "scroll_list",
            (false, Self::Detail) => "scroll_text",
        }
    }
}

#[derive(Component)]
pub(super) struct Skin(&'static str);

pub(super) fn draw(parent: &mut ChildSpawnerCommands, rail: Rail) {
    parent.spawn((
        rail,
        Node {
            position_type: PositionType::Absolute,
            left: px(0.),
            top: px(0.),
            width: Val::Percent(100.),
            height: Val::Percent(100.),
            ..default()
        },
        Visibility::Hidden,
    ));
}

/// Use the wrapped content extent, including blank lines and mixed spans.
/// ComputedNode is physical, while ScrollPosition is in logical pixels.
pub(super) fn measure(
    mut m: ResMut<Menu>,
    surface: surface::Surface,
    panes: Query<(Entity, &Pane, &ComputedNode), Changed<ComputedNode>>,
) {
    for (id, pane, node) in &panes {
        if !surface.owns(&m, id) {
            continue;
        }
        // A snapped viewport and its text can round to adjacent physical pixels.
        let excess =
            (node.content_size().y - node.size().y - 1.).max(0.) * node.inverse_scale_factor();
        let max = (excess / pane.0).ceil() as usize;
        if max != m.detail.max {
            m.detail.max = max;
            m.detail.offset = max.min(m.detail.offset);
            m.detail.state.changed = true;
        }
    }
}

/// Reuse the text and the five scrollbar images on drag, hover and wheel
/// events. Inspecting a different entry replaces just its detail rail.
pub(super) fn sync(
    mut commands: Commands,
    mut m: ResMut<Menu>,
    surface: surface::Surface,
    data: Res<PipData>,
    server: Res<crate::vector::Artwork>,
    mut panes: Query<(Entity, Ref<Pane>, &mut ScrollPosition)>,
    mut rails: Query<(Entity, Ref<Rail>, Option<&Children>, &mut Visibility)>,
    mut images: Query<(&mut Node, &mut ImageNode, &mut Skin)>,
) {
    if !m.open {
        return;
    }
    for (id, pane, mut position) in &mut panes {
        if (pane.is_added() || m.detail.state.changed) && surface.owns(&m, id) {
            let y = pane.0 * m.detail.offset as f32;
            if position.0.y != y {
                position.0.y = y;
            }
        }
    }
    for (entity, rail, children, mut visible) in &mut rails {
        let (state, max, offset) = match *rail {
            Rail::List => (&m.scroll, m.list_limit(), m.offset),
            Rail::Detail => (&m.detail.state, m.detail.max, m.detail.offset),
        };
        if (!rail.is_added() && !state.changed) || !surface.owns(&m, entity) {
            continue;
        }
        if max == 0 {
            visible.set_if_neq(Visibility::Hidden);
            continue;
        }
        visible.set_if_neq(Visibility::Inherited);
        let bar = Bar::new(&data, rail.key(&m), max, offset);
        if let Some(children) = children {
            let mut ids = children.into_iter().copied();
            bar.draw(state, |id, area| {
                let (mut node, mut image, mut skin) = images.get_mut(ids.next().unwrap()).unwrap();
                node.set_if_neq(m.stage.rect(area, Vec2::ZERO));
                if skin.0 != id {
                    skin.0 = id;
                    image.image = server.load(format!("pip/{id}"));
                }
            });
        } else {
            commands.entity(entity).with_children(|parent| {
                bar.draw(state, |id, area| {
                    parent.spawn((
                        Skin(id),
                        m.stage.rect(area, Vec2::ZERO),
                        ImageNode {
                            image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                            ..ImageNode::new(server.load(format!("pip/{id}")))
                        },
                    ));
                });
            });
        }
    }
    m.scroll.changed = false;
    m.detail.state.changed = false;
}

#[test]
fn each_camera_measures_and_closes_only_its_own_detail_pane() {
    use bevy::ecs::system::RunSystemOnce;
    let mut world = World::new();
    let views = [2, 7].map(|lines| {
        let camera = world.spawn_empty().id();
        let menu = Menu {
            camera: Some(camera),
            ..default()
        };
        let root = world.spawn(Node::default()).id();
        menu.bind_root(&mut world.commands(), root);
        let panel = world.spawn((ChildOf(root), Node::default())).id();
        let pane = world
            .spawn((
                ChildOf(panel),
                Pane(10.),
                ComputedNode {
                    size: vec2(100., 50.),
                    content_size: vec2(100., 50. + 10. * lines as f32),
                    inverse_scale_factor: 1.,
                    ..default()
                },
            ))
            .id();
        (camera, pane, lines)
    });
    world.flush();
    for (camera, _, lines) in views {
        world.insert_resource(Menu {
            camera: Some(camera),
            ..default()
        });
        world.run_system_once(measure).unwrap();
        assert_eq!(world.resource::<Menu>().detail.max, lines);
    }
    world.despawn(views[0].0);
    assert!(world.get_entity(views[0].1).is_err());
    assert!(world.get_entity(views[1].1).is_ok());
}

#[test]
fn list_arrows_repeat_and_thumb_drag_reuse_the_page_and_inspection() {
    use bevy::input::ButtonState;
    let mut data = PipData::default();
    for key in ["main", "journal", "save_main", "tab"] {
        data.layout.insert(key.into(), [0., 0., 20., 20.]);
    }
    data.layout
        .insert("scroll_list".into(), [990., 0., 20., 200.]);
    data.layout
        .insert("scroll_arrow".into(), [0., 0., 20., 10.]);
    data.layout.insert("scroll_grip".into(), [0., 0., 10., 5.]);
    let mut m = Menu {
        open: true,
        section: Section::Log,
        log_len: LOG_ROWS + 50,
        cursor: Some(vec2(1000., 195.)),
        ..default()
    };
    m.detail.rendered = true;
    let button = |state| MouseButtonInput {
        button: MouseButton::Left,
        state,
        window: Entity::PLACEHOLDER,
    };
    let down = button(ButtonState::Pressed);
    let up = button(ButtonState::Released);
    assert!(input(&mut m, &data, Some(&down), 0.));
    assert_eq!(m.offset, 1);
    input(&mut m, &data, None, REPEAT_DELAY);
    assert_eq!(m.offset, 2);
    assert!(input(&mut m, &data, Some(&up), 1.));
    let bar = Bar::new(&data, "scroll_list", m.list_limit(), m.offset);
    m.cursor = Some(bar.thumb.center());
    assert!(input(&mut m, &data, Some(&down), 2.));
    m.cursor = Some(vec2(1000., 250.));
    assert!(input(&mut m, &data, Some(&up), 2.1));
    assert_eq!(m.offset, 50);
    assert_eq!(m.visible_rows().len(), LOG_ROWS);
    assert!(m.scroll.changed && m.detail.rendered && !m.dirty);
}

#[test]
fn log_follows_late_messages_without_moving_a_reader_of_older_lines() {
    let mut m = Menu {
        open: true,
        section: Section::Log,
        ..default()
    };
    m.sync_history(LOG_ROWS - 1);
    assert_eq!(m.visible_rows().len(), LOG_ROWS - 1);
    m.sync_history(LOG_ROWS);
    assert!(m.needs_list_rail() && m.list_limit() == 0);
    m.scroll.changed = false;
    m.sync_history(LOG_ROWS + 1);
    assert!(m.scroll.changed);
    assert_eq!(m.offset, 1);
    m.offset = 0;
    m.sync_history(LOG_ROWS + 2);
    assert_eq!(m.offset, 0);
    m.sync_history(0);
    assert_eq!(m.visible_rows().len(), 0);
}

#[test]
fn controls_hide_and_restore_a_hint_when_its_binding_leaves_the_window() {
    let data = PipData::default();
    let mut m = Menu {
        section: Section::Controls,
        inspected: Target::Binding(Action::Dash, false),
        ..default()
    };
    assert!(m.control_tip().is_some());
    m.detail.rendered = true;
    m.scroll_to(&data, ROWS);
    assert!(m.control_tip().is_none() && !m.detail.rendered && !m.dirty);
    m.detail.rendered = true;
    m.scroll_to(&data, 0);
    assert!(m.control_tip().is_some() && !m.detail.rendered && !m.dirty);
}
