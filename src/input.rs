//! Physical events arrive once per frame. Gameplay reads Controls after
//! ApplyControls in FixedUpdate, even when there are zero or many steps per frame.
use bevy::{input::ButtonState, prelude::*, window::WindowEvent};
use std::{collections::HashMap, time::Duration};

#[cfg(feature = "client")]
pub mod rebind;

const DEFAULT_SHORTCUTS: [KeyCode; 12] = {
    use KeyCode::*;
    [
        Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0, Minus,
        Equal,
    ]
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Left,
    Right,
    Up,
    Down,
    Jump,
    Run,
    Dash,
    Hover,
    Punch,
    Interact,
    Telekinesis,
    Attack,
    Crack,
    Reload,
    Defend,
    Magic,
    Throw,
    Pet,
    Armor,
    Sats,
    Inventory,
    Pip,
    QuickHeal,
    QuickMana,
    SelectPrevious,
    SelectNext,
    UseItem,
    ItemPrevious,
    ItemNext,
    Status,
    Skills,
    Medical,
    Map,
    Quest,
    Look,
    Zoom,
    Shortcut1,
    Shortcut2,
    Shortcut3,
    Shortcut4,
    Shortcut5,
    Shortcut6,
    Shortcut7,
    Shortcut8,
    Shortcut9,
    Shortcut10,
    Shortcut11,
    Shortcut12,
    Spell1,
    Spell2,
    Spell3,
    Spell4,
    Fullscreen,
}

pub(crate) const SPELL_ACTIONS: [Action; 4] = [
    Action::Spell1,
    Action::Spell2,
    Action::Spell3,
    Action::Spell4,
];

pub(crate) const SHORTCUT_ACTIONS: [Action; DEFAULT_SHORTCUTS.len()] = {
    use Action::*;
    [
        Shortcut1, Shortcut2, Shortcut3, Shortcut4, Shortcut5, Shortcut6, Shortcut7, Shortcut8,
        Shortcut9, Shortcut10, Shortcut11, Shortcut12,
    ]
};

impl Action {
    // Ctr.keySit is shared by crouching, descending and dropping through shelves.
    #[expect(non_upper_case_globals, reason = "alias reads like an Action variant")]
    pub const Crouch: Self = Self::Down;

    fn bit(self) -> u64 {
        1 << self as u8
    }

    fn mask(actions: &[Self]) -> u64 {
        actions.iter().fold(0, |bits, a| bits | a.bit())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputButton {
    Key(KeyCode),
    Mouse(MouseButton),
    WheelUp,
    WheelDown,
}

impl InputButton {
    fn is_wheel(self) -> bool {
        matches!(self, Self::WheelUp | Self::WheelDown)
    }

    pub(crate) fn event(event: &WindowEvent) -> Option<(Self, ButtonState)> {
        match event {
            WindowEvent::KeyboardInput(k) if !k.repeat => Some((Self::Key(k.key_code), k.state)),
            WindowEvent::MouseButtonInput(b) => Some((Self::Mouse(b.button), b.state)),
            WindowEvent::MouseWheel(w) if w.y != 0. => Some((
                if w.y > 0. {
                    Self::WheelUp
                } else {
                    Self::WheelDown
                },
                ButtonState::Pressed,
            )),
            _ => None,
        }
    }
}

#[derive(Resource, Clone, PartialEq, Eq)]
pub struct Bindings(
    pub HashMap<InputButton, Action>,
    pub(crate) HashMap<Action, InputButton>,
);

impl Default for Bindings {
    fn default() -> Self {
        use Action::*;
        use InputButton::*;
        use KeyCode::*;
        // Ctr.keyXML. A dedicated Dash button is unassigned by default.
        let mut bindings = HashMap::from([
            (Key(KeyA), Left),
            (Key(KeyD), Right),
            (Key(KeyW), Up),
            (Key(KeyS), Down),
            (Key(Space), Jump),
            (Key(ShiftLeft), Run),
            (Key(ShiftRight), Run),
            (Key(KeyF), Punch),
            (Key(KeyE), Interact),
            (Key(KeyQ), Telekinesis),
            (Mouse(MouseButton::Right), Telekinesis),
            (Mouse(MouseButton::Left), Attack),
            (Key(KeyY), Crack),
            (Key(KeyR), Reload),
            (Key(KeyC), Defend),
            // Ctr.keyXML leaves the third and fourth spell keys unassigned.
            (Key(KeyZ), Spell1),
            (Key(KeyX), Spell2),
            (Key(KeyT), Magic),
            (Key(KeyG), Throw),
            (Key(KeyU), Pet),
            (Key(KeyN), Armor),
            (Key(KeyV), Sats),
            (Mouse(MouseButton::Middle), Sats),
            (Key(KeyI), Inventory),
            (Key(Tab), Pip),
            (Key(KeyH), QuickHeal),
            (Key(KeyB), QuickMana),
            (WheelUp, SelectPrevious),
            (WheelDown, SelectNext),
            (Key(KeyP), UseItem),
            (Key(BracketLeft), ItemPrevious),
            (Key(BracketRight), ItemNext),
            (Key(KeyO), Status),
            (Key(KeyK), Skills),
            (Key(KeyL), Medical),
            (Key(KeyM), Map),
            (Key(KeyJ), Quest),
            (Key(Semicolon), Look),
            (Key(Quote), Zoom),
            (Key(Enter), Fullscreen),
        ]);
        for (code, action) in DEFAULT_SHORTCUTS.into_iter().zip(SHORTCUT_ACTIONS) {
            bindings.insert(Key(code), action);
        }
        Self(bindings, default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub button: InputButton,
    pub action: Action,
    pub state: ButtonState,
    pub double_tap: bool,
    /// World point at this edge. Later motion in the same frame must not retarget a click.
    pub cursor: Option<Vec2>,
    held: u64,
}

impl Edge {
    /// The chord at this event, even if all buttons are up by the next step.
    pub fn held(self, action: Action) -> bool {
        self.held & action.bit() != 0
    }

    // Hide a command from the entire chord, even on unrelated edges.
    fn visible_without(&mut self, mask: u64) -> bool {
        self.held &= !mask;
        self.action.bit() & mask == 0
    }
}

#[derive(Resource, Debug, Default)]
pub struct Controls {
    held: u64,
    edges: Vec<Edge>,
    consumed: u64,
    separate_hover: bool,
    #[cfg(feature = "physics")]
    pub(crate) compulsion: Option<Compulsion>,
    #[cfg(feature = "physics")]
    automatic_consumed: bool,
    #[cfg(feature = "physics")]
    suppressed: bool,
}

/// UnitPlayer retains its involuntary aim and trigger through Ctr.clearAll.
/// Neither field represents a physical click or a cursor movement.
#[cfg(feature = "physics")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Compulsion {
    pub aim: Vec2,
    pub active: bool,
}

impl Controls {
    #[cfg(test)]
    pub(crate) fn holding(actions: &[Action]) -> Self {
        Self {
            held: Action::mask(actions),
            ..default()
        }
    }

    #[cfg(test)]
    pub(crate) fn pressing(keys: &[KeyCode]) -> Self {
        let mut pending = Pending::default();
        let bindings = Bindings::default();
        for &key in keys {
            pending.button(
                InputButton::Key(key),
                ButtonState::Pressed,
                &bindings,
                Duration::ZERO,
                None,
            );
        }
        Self {
            held: pending.held,
            edges: pending.edges,
            ..default()
        }
    }

    /// A selector click belongs to the selector until the physical release,
    /// including subsequent fixed ticks in the same rendered frame.
    pub fn consume(&mut self, actions: &[Action]) {
        let mask = Action::mask(actions);
        self.consumed |= self.held & mask;
        self.mask_step(mask);
    }

    /// A later action can end a held command after its current invocation.
    /// Leave the current step's press and held state available to the reader.
    #[cfg(feature = "physics")]
    pub(crate) fn consume_after_step(&mut self, action: Action) {
        self.consumed |= self.held & action.bit();
    }

    fn mask_step(&mut self, mask: u64) {
        self.held &= !mask;
        self.edges.retain_mut(|edge| edge.visible_without(mask));
    }

    /// Redirect this step only. Keep the modifiers of clicks that began and
    /// ended between physics ticks, just as for a physical punch key.
    #[cfg(feature = "physics")]
    pub(crate) fn unarmed_attack(&mut self) {
        use Action::{Attack, Punch};
        let redirect = |mask: &mut u64| {
            if *mask & Attack.bit() != 0 {
                *mask = (*mask & !Attack.bit()) | Punch.bit();
            }
        };
        redirect(&mut self.held);
        for edge in &mut self.edges {
            if edge.action == Attack {
                edge.action = Punch;
            }
            redirect(&mut edge.held);
        }
    }

    #[cfg(feature = "physics")]
    pub(crate) fn suppress_camp_actions(&mut self) {
        use Action::*;
        self.consume(&[Attack, Punch, Magic, Throw, Crack]);
        // Blink runs before the motor and interactions. Preserve the next
        // tick's held/release input for it, unlike the other camp actions.
        self.mask_step(Telekinesis.bit());
    }

    #[cfg(feature = "physics")]
    fn block_weapon_commands(&mut self, form_action: bool, mut mask: u64) {
        // In the two alternate forms F restores the player or teleports.
        // The motor leaves the form's action to its own handler.
        if !form_action {
            mask |= Action::Punch.bit();
        }
        self.mask_step(mask | Action::Throw.bit() | Action::Magic.bit() | Action::Reload.bit());
    }

    #[cfg(feature = "physics")]
    pub(crate) fn suppress_attacks(&mut self, form_action: bool) {
        self.compulsion = None;
        // UnitPlayer.control keeps movement, item shortcuts and independent
        // support spells active while atkPoss is zero.
        self.block_weapon_commands(form_action, Action::Attack.bit() | Action::Sats.bit());
    }

    #[cfg(feature = "physics")]
    pub(crate) fn compel(&mut self, attack: Compulsion, form_action: bool) {
        self.compulsion = Some(attack);
        self.automatic_consumed = false;
        self.block_weapon_commands(form_action, 0);
    }

    #[cfg(feature = "physics")]
    pub(crate) fn automatic(&self) -> bool {
        !self.suppressed && !self.automatic_consumed && self.compulsion.is_some_and(|a| a.active)
    }

    #[cfg(feature = "physics")]
    pub(crate) fn attacking(&self) -> bool {
        self.active(Action::Attack) || self.automatic()
    }

    /// A primary action spent cancelling targeting cannot fire in the same
    /// step. The next step still sees the original involuntary trigger.
    #[cfg(feature = "physics")]
    pub(crate) fn consume_attack(&mut self) {
        self.consume(&[Action::Attack]);
        self.automatic_consumed = true;
    }

    /// Ignore this fixed step only. ApplyControls supplies any buttons that
    /// are still held on the next step, without inventing another press.
    #[cfg(feature = "physics")]
    pub(crate) fn suppress_step(&mut self) {
        self.suppressed = true;
        self.held = 0;
        self.edges.clear();
    }

    #[cfg(feature = "physics")]
    pub(crate) fn suppressed(&self) -> bool {
        self.suppressed
    }

    pub fn held(&self, action: Action) -> bool {
        self.held & action.bit() != 0
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// A release and another press can both arrive before the next fixed
    /// step. The current trigger owns the newer cursor and modifier snapshot.
    pub(crate) fn press_edge(&self, action: Action) -> Option<Edge> {
        self.edges
            .iter()
            .rfind(|e| e.action == action && e.state.is_pressed())
            .copied()
    }

    pub(crate) fn release_edge(&self, action: Action) -> Option<Edge> {
        self.edges
            .iter()
            .rfind(|e| e.action == action && !e.state.is_pressed())
            .copied()
    }

    pub fn pressed(&self, action: Action) -> bool {
        self.press_edge(action).is_some()
    }

    /// A complete tap between fixed steps counts for this step only.
    pub(crate) fn active(&self, action: Action) -> bool {
        self.held(action) || self.pressed(action)
    }

    pub fn released(&self, action: Action) -> bool {
        self.release_edge(action).is_some()
    }

    pub fn pressed_with(&self, action: Action, modifier: Action) -> bool {
        self.edges
            .iter()
            .any(|e| e.action == action && e.state.is_pressed() && e.held(modifier))
    }

    /// Either key may complete the chord. Disjoint taps in one batch don't qualify.
    pub(crate) fn chord(&self, a: Action, b: Action) -> bool {
        self.held(a) && self.held(b) || self.pressed_with(a, b) || self.pressed_with(b, a)
    }

    fn fixed_slots() -> impl Iterator<Item = Action> {
        SPELL_ACTIONS
            .into_iter()
            .chain([Action::Throw, Action::Magic])
    }

    #[cfg(feature = "client")]
    pub(crate) fn slot_for(action: Action, shifted: bool) -> Option<u8> {
        let row = SHORTCUT_ACTIONS.len();
        if let Some(index) = SHORTCUT_ACTIONS.iter().position(|&key| key == action) {
            return Some((index + 1 + usize::from(shifted) * row) as u8);
        }
        Self::fixed_slots()
            .position(|key| key == action)
            .map(|i| (2 * row + i + 1) as u8)
    }

    pub(crate) fn shortcut(slot: u8) -> Option<(Action, bool)> {
        let i = usize::from(slot.checked_sub(1)?);
        let row = SHORTCUT_ACTIONS.len();
        if i < 2 * row {
            return Some((SHORTCUT_ACTIONS[i % row], i >= row));
        }
        // Defend has a HUD label, but cannot be assigned in the inventory.
        Self::fixed_slots()
            .chain([Action::Defend])
            .nth(i - 2 * row)
            .map(|key| (key, false))
    }

    /// Both rows share physical keys. A tap uses the Run modifier
    /// at the key press, even if both keys are released before the next tick.
    pub fn shortcut_pressed(&self, slot: u8) -> bool {
        Self::shortcut(slot).is_some_and(|(action, shifted)| {
            self.edges.iter().any(|edge| {
                edge.action == action
                    && edge.state.is_pressed()
                    && edge.held(Action::Run) == shifted
            })
        })
    }

    /// A key held while busy uses the current modifier when it becomes usable.
    pub fn shortcut_held(&self, slot: u8) -> bool {
        Self::shortcut(slot)
            .is_some_and(|(action, shifted)| self.held(action) && self.held(Action::Run) == shifted)
    }

    pub fn double_tapped(&self, action: Action) -> bool {
        self.edges
            .iter()
            .any(|e| e.action == action && e.double_tap)
    }

    pub(crate) fn hover_button(&self) -> Action {
        if self.separate_hover {
            Action::Hover
        } else {
            Action::Jump
        }
    }

    // Accept either order within a tick, but only during the second
    // direction press. Two disjoint taps queued before a tick are not a chord.
    pub(crate) fn dash_direction(&self, facing: i8, reversed: bool) -> Option<i8> {
        use Action::*;
        let steer = |axis: i8| if reversed { -axis } else { axis };
        let mut second = None;
        for edge in &self.edges {
            if !edge.state.is_pressed() {
                if second == Some(edge.action) {
                    second = None;
                }
                continue;
            }
            match edge.action {
                Dash => {
                    let axis = i8::from(edge.held(Right)) - i8::from(edge.held(Left));
                    return Some(if axis == 0 { facing } else { steer(axis) });
                }
                Left | Right if edge.double_tap => second = Some(edge.action),
                Run => {}
                _ => continue,
            }
            if let Some(direction) = second
                && edge.held(Run)
            {
                return Some(steer(if direction == Left { -1 } else { 1 }));
            }
        }
        None
    }
}

#[derive(Resource, Default)]
pub(crate) struct Pending {
    // Remember each binding until release, even if remapped while held.
    down: HashMap<InputButton, Action>,
    last_release: HashMap<Action, Duration>,
    held: u64,
    edges: Vec<Edge>,
    unfocused: bool,
    story_blocked: bool,
    pub(crate) cursor: Option<Vec2>,
    #[cfg(feature = "client")]
    view: ViewButtons,
}

// Camera.calc keeps running when S.A.T.S. has stopped the world clock.
// Track its buttons in the original event stream, independently of fixed ticks.
#[cfg(feature = "client")]
#[derive(Default)]
struct ViewButtons {
    down: HashMap<InputButton, Action>,
    zooms: usize,
}

#[cfg(feature = "client")]
impl ViewButtons {
    fn button(&mut self, button: InputButton, state: ButtonState, bindings: &Bindings) {
        if !state.is_pressed() {
            self.down.remove(&button);
            return;
        }
        let Some(action @ (Action::Look | Action::Zoom)) = bindings.0.get(&button).copied() else {
            return;
        };
        if action == Action::Zoom && !self.down.values().any(|a| *a == action) {
            self.zooms += 1;
        }
        if !button.is_wheel() {
            self.down.insert(button, action);
        }
    }
}

impl Pending {
    #[cfg(feature = "client")]
    pub(crate) fn looking(&self) -> bool {
        self.view.down.values().any(|a| *a == Action::Look)
    }

    #[cfg(feature = "client")]
    pub(crate) fn zooms(&self) -> usize {
        self.view.zooms
    }

    fn cancel(&mut self, controls: &mut Controls) {
        self.down.clear();
        self.held = 0;
        self.clear_step(controls);
    }

    fn cancel_all(&mut self, controls: &mut Controls) {
        self.cancel(controls);
        #[cfg(feature = "client")]
        {
            self.view = default();
        }
    }

    fn clear_step(&mut self, controls: &mut Controls) {
        self.last_release.clear();
        self.edges.clear();
        controls.held = 0;
        controls.consumed = 0;
        controls.edges.clear();
    }

    // UnitPlayer.controlOff calls Ctr.clearAll once, leaving Shift down.
    // A dialogue, an opaque fade and revival may overlap without an
    // intervening gameplay step. Treat them as one continuous lock.
    #[cfg(feature = "physics")]
    fn gate_story(&mut self, controls: &mut Controls, story: Option<&crate::story::StoryState>) {
        let blocked = story.is_some_and(|s| s.input_blocked());
        if blocked && !self.story_blocked {
            self.down.retain(|_, action| *action == Action::Run);
            self.held &= Action::Run.bit();
            self.clear_step(controls);
        }
        self.story_blocked = blocked;
    }

    // Keep held movement, modifiers and interaction through the wheel. Only
    // attack and telekinesis are repurposed as confirm/cancel until release.
    fn capture_selector(&mut self, controls: &mut Controls) {
        let mask = Action::Attack.bit() | Action::Telekinesis.bit();
        self.down.retain(|_, action| action.bit() & mask == 0);
        self.held &= !mask;
        self.edges.retain_mut(|edge| edge.visible_without(mask));
        controls.mask_step(mask);
        controls.consumed &= !mask;
    }

    fn button(
        &mut self,
        button: InputButton,
        state: ButtonState,
        bindings: &Bindings,
        now: Duration,
        cursor: Option<Vec2>,
    ) {
        let action = if state.is_pressed() {
            let Some(&action) = bindings.0.get(&button) else {
                return;
            };
            if self.story_blocked
                && !matches!(
                    action,
                    Action::Left | Action::Right | Action::Up | Action::Down | Action::Run
                )
            {
                return;
            }
            let std::collections::hash_map::Entry::Vacant(entry) = self.down.entry(button) else {
                return;
            };
            entry.insert(action);
            if self.held & action.bit() != 0 {
                return;
            }
            self.held |= action.bit();
            action
        } else {
            let Some(action) = self.down.remove(&button) else {
                return;
            };
            if self.down.values().any(|&other| other == action) {
                return;
            }
            self.held &= !action.bit();
            action
        };

        // Only a direction or modifier still held on return can resume.
        // Never buffer taps or double-taps across that boundary.
        if self.story_blocked {
            return;
        }

        // Ctr.dubleT counts from release to press, strictly below 5 steps at 30 Hz.
        let mut double_tap = false;
        if matches!(action, Action::Left | Action::Right | Action::Down) {
            if state.is_pressed() {
                double_tap = self
                    .last_release
                    .remove(&action)
                    .is_some_and(|then| now.saturating_sub(then) * 30 < Duration::from_secs(5));
            } else {
                self.last_release.insert(action, now);
            }
        }
        self.edges.push(Edge {
            button,
            action,
            state,
            double_tap,
            cursor,
            held: self.held,
        });
    }
}

/// A new world must not inherit held buttons or queued events. Keep the
/// window's pointer and focus, and the hover mode derived from the profile.
#[cfg(feature = "client")]
pub(crate) fn reset_session(world: &mut World) {
    world.resource_scope(|world, mut pending: Mut<Pending>| {
        let mut controls = world.resource_mut::<Controls>();
        pending.cancel_all(&mut controls);
        controls.compulsion = None;
    });
}

/// First and PreUpdate read the same event stream. The event closing a menu
/// belongs to that menu, but later events in the same frame belong to play.
#[derive(Resource, Default)]
pub(crate) struct UiCapture {
    pub through: Option<usize>,
    /// A room download stops time without taking ownership of held controls.
    pub streaming: bool,
    pub selecting: bool,
    pub selector_through: Option<usize>,
    /// Suppress global shortcuts while the player assigns the next button.
    #[cfg(feature = "client")]
    pub rebinding: bool,
    #[cfg(feature = "client")]
    pub console: bool,
}

#[derive(bevy::ecs::system::SystemParam)]
struct Capture<'w> {
    ui: Res<'w, UiCapture>,
    #[cfg(feature = "physics")]
    story: Option<Res<'w, crate::story::StoryState>>,
    #[cfg(feature = "client")]
    sats: Option<Res<'w, crate::play::sats::Sats>>,
    #[cfg(feature = "client")]
    pointer: Option<ResMut<'w, crate::play::Pointer>>,
}

fn collect(
    mut events: MessageReader<WindowEvent>,
    time: Res<Time<Virtual>>,
    bindings: Res<Bindings>,
    mut pending: ResMut<Pending>,
    mut controls: ResMut<Controls>,
    capture: Capture,
    #[cfg(feature = "client")] camera: Query<(&Camera, &GlobalTransform)>,
) {
    let paused = time.is_paused() && !capture.ui.selecting && !capture.ui.streaming;
    #[cfg(feature = "physics")]
    pending.gate_story(&mut controls, capture.story.as_deref());
    if bindings.is_changed() {
        controls.separate_hover = bindings.0.values().any(|&action| action == Action::Hover);
    }
    #[cfg(feature = "client")]
    let planning = capture.sats.as_ref().is_some_and(|sats| sats.planning());
    // Resolve edges and the persistent pointer against the same camera. Keep
    // the cursor at each edge, even if it moves again before the fixed step.
    #[cfg(feature = "client")]
    let camera = camera.single().ok();
    #[cfg(feature = "client")]
    let project = |pos| {
        let (view, transform) = camera?;
        view.viewport_to_world_2d(transform, pos).ok()
    };
    #[cfg(feature = "client")]
    {
        pending.view.zooms = 0;
        if !planning && (paused || pending.story_blocked || capture.ui.through.is_some()) {
            pending.view.down.clear();
        }
    }
    if paused || capture.ui.through.is_some() {
        pending.cancel(&mut controls);
    } else if capture.ui.selector_through.is_some() {
        pending.capture_selector(&mut controls);
    }
    // Use the unified stream to preserve ordering between keyboard and mouse.
    for (event, id) in events.read_with_id() {
        match event {
            WindowEvent::CursorMoved(motion) => {
                pending.cursor = Some(motion.position);
                continue;
            }
            WindowEvent::CursorLeft(_) => {
                pending.cursor = None;
                continue;
            }
            WindowEvent::WindowFocused(focus) => {
                pending.unfocused = !focus.focused;
                if pending.unfocused {
                    pending.cursor = None;
                    pending.cancel_all(&mut controls);
                }
                continue;
            }
            WindowEvent::KeyboardFocusLost(_) => {
                pending.cancel_all(&mut controls);
                continue;
            }
            _ => {}
        }
        if pending.unfocused {
            continue;
        }
        let Some((button, state)) = InputButton::event(event) else {
            continue;
        };
        if capture.ui.streaming && state.is_pressed() {
            continue;
        }
        let selecting =
            capture.ui.selecting || capture.ui.selector_through.is_some_and(|end| id.id <= end);
        if selecting && state.is_pressed() && bindings.0.get(&button) != Some(&Action::Run) {
            continue;
        }
        let playable = !paused && capture.ui.through.is_none_or(|end| id.id > end);
        #[cfg(feature = "client")]
        if playable && !pending.story_blocked || planning {
            pending.view.button(button, state, &bindings);
        }
        if playable {
            #[cfg(feature = "client")]
            let point = pending.cursor.and_then(project);
            #[cfg(not(feature = "client"))]
            let point = None;
            pending.button(button, state, &bindings, time.elapsed(), point);
            if button.is_wheel() {
                pending.button(
                    button,
                    ButtonState::Released,
                    &bindings,
                    time.elapsed(),
                    point,
                );
            }
        }
    }
    #[cfg(feature = "client")]
    if let Some(mut pointer) = capture.pointer
        && camera.is_some()
    {
        pointer.0 = pending.cursor.and_then(project);
    }
}

fn apply(
    mut pending: ResMut<Pending>,
    mut controls: ResMut<Controls>,
    #[cfg(feature = "physics")] story: Option<Res<crate::story::StoryState>>,
) {
    #[cfg(feature = "physics")]
    {
        controls.suppressed = false;
        // A scene may take control between fixed ticks in one render frame.
        pending.gate_story(&mut controls, story.as_deref());
        if pending.story_blocked {
            return;
        }
    }
    std::mem::swap(&mut controls.edges, &mut pending.edges);
    pending.edges.clear();
    let mut consumed = controls.consumed;
    if consumed != 0 {
        controls.edges.retain_mut(|edge| {
            let visible = edge.visible_without(consumed);
            if !edge.state.is_pressed() {
                consumed &= !edge.action.bit();
            }
            visible
        });
    }
    controls.consumed = consumed;
    controls.held = pending.held & !consumed;
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ApplyControls;

#[cfg(feature = "client")]
#[test]
fn inventory_shortcuts_and_hud_labels_share_the_same_slots() {
    for slot in 1..=30 {
        let (action, shifted) = Controls::shortcut(slot).unwrap();
        assert_eq!(Controls::slot_for(action, shifted), Some(slot));
    }
    assert_eq!(Controls::slot_for(Action::Throw, true), Some(29));
    assert_eq!(Controls::slot_for(Action::Magic, true), Some(30));
    assert_eq!(Controls::shortcut(31), Some((Action::Defend, false)));
    assert_eq!(Controls::slot_for(Action::Defend, false), None);
    assert_eq!(Controls::shortcut(0), None);
    assert_eq!(Controls::shortcut(32), None);
}

#[test]
fn rapid_repress_uses_the_new_aim_and_keeps_the_modifier_at_that_press() {
    use ButtonState::{Pressed, Released};
    let mut pending = Pending::default();
    let keys = Bindings::default();
    let fire = InputButton::Mouse(MouseButton::Left);
    let run = InputButton::Key(KeyCode::ShiftLeft);
    for (key, state, aim) in [
        (fire, Pressed, Vec2::X),
        (fire, Released, Vec2::X),
        (run, Pressed, Vec2::Y),
        (fire, Pressed, Vec2::Y),
        (run, Released, Vec2::Y),
    ] {
        pending.button(key, state, &keys, Duration::ZERO, Some(aim));
    }
    let controls = Controls {
        edges: pending.edges,
        held: pending.held,
        ..default()
    };
    let press = controls.press_edge(Action::Attack).unwrap();
    assert_eq!(press.cursor, Some(Vec2::Y));
    assert!(press.held(Action::Run) && !controls.held(Action::Run));
    assert!(controls.held(Action::Attack) && controls.released(Action::Attack));
}

#[cfg(feature = "physics")]
#[test]
fn unarmed_taps_share_ground_strikes_and_air_stomps_with_punch() {
    use crate::{
        motor::{HoofStroke, Player},
        room::Room,
        terrain::Support,
    };
    use ButtonState::{Pressed, Released};
    let mut room = Room::test_grid(6, 6);
    room.tiles[..6]
        .iter_mut()
        .for_each(|tile| tile.solid = true);
    let keys = Bindings::default();
    for rear in [false, true] {
        let mut pending = Pending::default();
        let run = InputButton::Key(KeyCode::ShiftLeft);
        let fire = InputButton::Mouse(MouseButton::Left);
        for (key, state) in [
            (run, Pressed),
            (fire, Pressed),
            (fire, Released),
            (run, Released),
        ] {
            if rear || key == fire {
                pending.button(key, state, &keys, Duration::ZERO, None);
            }
        }
        let mut controls = Controls {
            edges: pending.edges,
            held: pending.held,
            ..default()
        };
        controls.unarmed_attack();
        assert!(!controls.attacking());
        let mut ground = Player::new(vec2(3., 1.));
        ground.support = Some(Support::Ground);
        ground.advance(&room, &controls, 1. / 128., |_| {});
        assert_eq!(
            ground.strike.unwrap().stroke,
            if rear {
                HoofStroke::Rear
            } else {
                HoofStroke::Front
            }
        );
        let mut air = Player::new(vec2(3., 3.));
        air.advance(&room, &controls, 1. / 128., |_| {});
        assert!(air.force_stomp && air.strike.is_none());
    }
}

#[cfg(feature = "physics")]
#[test]
fn compulsion_never_synthesizes_a_click_or_blocks_independent_spells() {
    let mut input = Controls::holding(&[
        Action::Throw,
        Action::Reload,
        Action::Defend,
        Action::Punch,
        SPELL_ACTIONS[0],
    ]);
    let attack = Compulsion {
        aim: Vec2::ONE,
        active: true,
    };
    input.compel(attack, false);
    assert!(input.automatic());
    assert!(!input.pressed(Action::Attack) && !input.held(Action::Attack));
    assert!(input.held(Action::Defend) && input.held(SPELL_ACTIONS[0]));
    assert!(!input.held(Action::Reload) && !input.held(Action::Throw));
    assert!(!input.held(Action::Punch));
    input.consume_attack();
    assert!(!input.automatic());
    let next = input.compulsion.unwrap();
    assert!(next.active);
    input.compel(next, false);
    assert!(input.automatic());
    input.suppress_step();
    assert!(!input.automatic());
}

#[cfg(feature = "physics")]
#[test]
fn compulsion_keeps_its_aim_and_trigger_through_pause_and_cover() {
    let mut app = App::new();
    app.init_resource::<Time<Virtual>>()
        .add_plugins(ControlsPlugin);
    let world = app.world_mut();
    for active in [false, true] {
        let attack = Compulsion {
            aim: vec2(9., 4.),
            active,
        };
        world.resource_mut::<Controls>().compel(attack, false);
        world.resource_mut::<Time<Virtual>>().pause();
        world.run_schedule(PreUpdate);
        world.resource_mut::<Time<Virtual>>().unpause();
        world.run_schedule(FixedUpdate);
        {
            let mut controls = world.resource_mut::<Controls>();
            assert_eq!(controls.attacking(), active);
            controls.suppress_step();
            assert!(controls.suppressed() && !controls.attacking());
        }
        world.run_schedule(FixedUpdate);
        let controls = world.resource::<Controls>();
        assert!(!controls.suppressed());
        assert_eq!(controls.attacking(), active);
        assert_eq!(controls.compulsion.unwrap().aim, attack.aim);
    }
}

#[cfg(feature = "physics")]
#[test]
fn compulsion_preserves_form_actions_but_blocks_a_normal_kick() {
    let press = || {
        let mut pending = Pending::default();
        pending.button(
            InputButton::Key(KeyCode::KeyF),
            ButtonState::Pressed,
            &Bindings::default(),
            Duration::ZERO,
            None,
        );
        Controls {
            edges: pending.edges,
            held: pending.held,
            ..default()
        }
    };
    let mut shadow = press();
    shadow.suppress_attacks(false);
    assert!(!shadow.pressed(Action::Punch) && !shadow.held(Action::Punch));
    let mut rat = press();
    rat.suppress_attacks(true);
    assert!(rat.pressed(Action::Punch));
    let mut alicorn = press();
    alicorn.compel(
        Compulsion {
            aim: Vec2::ZERO,
            active: true,
        },
        true,
    );
    assert!(alicorn.pressed(Action::Punch));
    for mut form in [rat, alicorn] {
        form.consume(&[Action::Punch]);
        assert!(!form.pressed(Action::Punch) && !form.held(Action::Punch));
    }
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ReadButtons;

pub struct ControlsPlugin;

impl Plugin for ControlsPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<WindowEvent>()
            .init_resource::<Bindings>()
            .init_resource::<UiCapture>()
            .init_resource::<Pending>()
            .init_resource::<Controls>()
            .add_systems(PreUpdate, collect)
            .add_systems(FixedUpdate, apply.in_set(ReadButtons).in_set(ApplyControls));
    }
}

#[cfg(test)]
fn mouse(button: MouseButton, state: ButtonState) -> WindowEvent {
    WindowEvent::MouseButtonInput(bevy::input::mouse::MouseButtonInput {
        button,
        state,
        window: Entity::PLACEHOLDER,
    })
}

#[cfg(feature = "physics")]
#[test]
fn dash_consumes_the_jump_chord_only_when_the_dodge_starts() {
    use crate::{motor::Player, terrain::Support};
    let room = crate::creature::tests::arena();
    let input = {
        let mut input = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyD, KeyCode::Space]);
        input
            .edges
            .iter_mut()
            .find(|e| e.action == Action::Right)
            .unwrap()
            .double_tap = true;
        input
    };
    for ready in [false, true] {
        let mut actor = Player::new(vec2(3., 1.));
        actor.support = Some(Support::Ground);
        actor.stamina = if ready { 201. } else { 200. };
        let release = actor.move_body(&room, &input, 1. / 128., &default(), |_| {});
        assert_eq!(release, ready);
        assert_eq!(actor.evading(), ready);
        assert_eq!(actor.grounded_jump_pressed, !ready);
        assert!(actor.velocity.y > 0.);
    }
}

#[cfg(feature = "physics")]
#[test]
fn control_lock_resumes_new_movement_without_replaying_buttons() {
    use crate::story::StoryState;
    use ButtonState::{Pressed, Released};
    use MouseButton::{Back, Forward, Left, Middle};
    let mut app = App::new();
    app.init_resource::<Time<Virtual>>()
        .init_resource::<StoryState>()
        .add_plugins(ControlsPlugin);
    let world = app.world_mut();
    for (key, action) in [
        (Back, Action::Left),
        (Forward, Action::Right),
        (Middle, Action::Run),
    ] {
        world
            .resource_mut::<Bindings>()
            .0
            .insert(InputButton::Mouse(key), action);
    }
    for key in [Back, Middle, Left] {
        world.write_message(mouse(key, Pressed));
    }
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert!(world.resource::<Controls>().held(Action::Left));

    // Defeat can start or end between two ticks in the same render frame.
    world.resource_mut::<StoryState>().defeat = 200.;
    world.run_schedule(FixedUpdate);
    for state in [Pressed, Released, Pressed] {
        world.write_message(mouse(Forward, state));
    }
    world.write_message(mouse(Left, Released));
    world.write_message(mouse(Left, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert_eq!(world.resource::<Controls>().held, 0);
    #[cfg(feature = "client")]
    {
        world.insert_resource(StoryState::loaded(true));
        world.run_schedule(PreUpdate);
        world.run_schedule(FixedUpdate);
        assert_eq!(world.resource::<Controls>().held, 0);
    }
    world.insert_resource(StoryState::default());
    world.run_schedule(FixedUpdate);
    let input = world.resource::<Controls>();
    assert_eq!(input.held, Action::Right.bit() | Action::Run.bit());
    assert!(input.edges().is_empty());

    world.resource_mut::<StoryState>().control = false;
    world.write_message(mouse(Back, Released));
    world.write_message(mouse(Back, Pressed));
    world.run_schedule(PreUpdate);
    world.resource_mut::<Time<Virtual>>().pause();
    world.run_schedule(PreUpdate);
    world.resource_mut::<StoryState>().control = true;
    world.resource_mut::<Time<Virtual>>().unpause();
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert_eq!(world.resource::<Controls>().held, 0);
}

#[test]
fn streaming_keeps_held_controls_and_releases_but_never_queues_an_attack() {
    use ButtonState::{Pressed, Released};
    let mut app = App::new();
    app.init_resource::<Time<Virtual>>()
        .add_plugins(ControlsPlugin);
    let world = app.world_mut();
    world
        .resource_mut::<Bindings>()
        .0
        .insert(InputButton::Mouse(MouseButton::Back), Action::Right);
    world.write_message(mouse(MouseButton::Back, Pressed));
    world.write_message(mouse(MouseButton::Right, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);

    world.resource_mut::<Time<Virtual>>().pause();
    world.resource_mut::<UiCapture>().streaming = true;
    world.write_message(mouse(MouseButton::Right, Released));
    world.write_message(mouse(MouseButton::Left, Pressed));
    world.run_schedule(PreUpdate);
    world.resource_mut::<UiCapture>().streaming = false;
    world.resource_mut::<Time<Virtual>>().unpause();
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    let controls = world.resource::<Controls>();
    assert!(controls.held(Action::Right) && !controls.pressed(Action::Right));
    assert!(controls.released(Action::Telekinesis));
    assert!(!controls.held(Action::Attack) && !controls.pressed(Action::Attack));
}

#[test]
fn selector_click_does_not_fire_on_resume_or_interrupt_an_interaction() {
    use ButtonState::{Pressed, Released};
    let mut app = App::new();
    app.init_resource::<Time<Virtual>>()
        .add_plugins(ControlsPlugin);
    let world = app.world_mut();
    let mut keys = Bindings::default();
    let hold = InputButton::Mouse(MouseButton::Back);
    keys.0.insert(hold, Action::Interact);
    world.insert_resource(keys);
    world.write_message(mouse(MouseButton::Back, Pressed));
    world.write_message(mouse(MouseButton::Left, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert!(world.resource::<Controls>().held(Action::Attack));

    world.resource_mut::<Time<Virtual>>().pause();
    let release = world
        .write_message(mouse(MouseButton::Left, Released))
        .unwrap();
    world.resource_mut::<UiCapture>().selecting = true;
    world.resource_mut::<UiCapture>().selector_through = Some(release.id);
    world.run_schedule(PreUpdate);
    let click = world
        .write_message(mouse(MouseButton::Left, Pressed))
        .unwrap();
    world.resource_mut::<UiCapture>().selecting = false;
    world.resource_mut::<UiCapture>().selector_through = Some(click.id);
    world.resource_mut::<Time<Virtual>>().unpause();
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    let controls = world.resource::<Controls>();
    assert!(controls.held(Action::Interact));
    assert!(!controls.held(Action::Attack) && !controls.pressed(Action::Attack));

    world.resource_mut::<UiCapture>().selector_through = None;
    world.write_message(mouse(MouseButton::Left, Released));
    world.write_message(mouse(MouseButton::Left, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    let controls = world.resource::<Controls>();
    assert!(controls.pressed(Action::Attack) && !controls.released(Action::Attack));
}
