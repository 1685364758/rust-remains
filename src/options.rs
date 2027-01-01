//! Player preferences persist independently of a character or its progress.
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Discriminants are saved bit positions. Keep their order stable.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PickupRule {
    WeaponNew,
    WeaponRep,
    AmmoAll,
    AmmoTek,
    ExplAll,
    MedAll,
    HimAll,
    EqipAll,
    StuffAll,
    Val,
    Book,
    Food,
    Comp,
    Ingr,
}

impl PickupRule {
    pub const ALL: [Self; 14] = [
        Self::WeaponNew,
        Self::WeaponRep,
        Self::AmmoAll,
        Self::AmmoTek,
        Self::ExplAll,
        Self::MedAll,
        Self::HimAll,
        Self::EqipAll,
        Self::StuffAll,
        Self::Val,
        Self::Book,
        Self::Food,
        Self::Comp,
        Self::Ingr,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::WeaponNew => "vsWeaponNew",
            Self::WeaponRep => "vsWeaponRep",
            Self::AmmoAll => "vsAmmoAll",
            Self::AmmoTek => "vsAmmoTek",
            Self::ExplAll => "vsExplAll",
            Self::MedAll => "vsMedAll",
            Self::HimAll => "vsHimAll",
            Self::EqipAll => "vsEqipAll",
            Self::StuffAll => "vsStuffAll",
            Self::Val => "vsVal",
            Self::Book => "vsBook",
            Self::Food => "vsFood",
            Self::Comp => "vsComp",
            Self::Ingr => "vsIngr",
        }
    }
}

/// Unit.damage distinguishes independent numbers from an accumulating hit.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DamageDisplay {
    Hidden,
    Individual,
    #[default]
    Grouped,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Zoom {
    Native,
    Fill,
    #[default]
    Fit,
    Magnified,
}

#[cfg(feature = "client")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Previous,
    Next,
}

#[cfg(feature = "client")]
impl Step {
    fn select<T: Copy + PartialEq>(self, order: &[T], current: T) -> T {
        let index = order.iter().position(|&v| v == current).unwrap();
        let n = order.len();
        order[match self {
            Self::Previous => (index + n - 1) % n,
            Self::Next => (index + 1) % n,
        }]
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    #[default]
    VSync,
    Fps60,
    Fps120,
    Fps240,
    Unlimited,
}

#[cfg(feature = "client")]
impl FrameRate {
    pub const ALL: [Self; 5] = [
        Self::VSync,
        Self::Fps60,
        Self::Fps120,
        Self::Fps240,
        Self::Unlimited,
    ];

    pub(crate) fn step(self, step: Step) -> Self {
        step.select(&Self::ALL, self)
    }

    pub(crate) fn limit(self) -> Option<u32> {
        match self {
            Self::VSync | Self::Unlimited => None,
            Self::Fps60 => Some(60),
            Self::Fps120 => Some(120),
            Self::Fps240 => Some(240),
        }
    }
}

impl Zoom {
    #[cfg(feature = "client")]
    pub(crate) fn step(self, step: Step) -> Self {
        use Zoom::*;
        step.select(&[Native, Fill, Fit, Magnified], self)
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Native => "zoom0",
            Self::Fill => "zoom1",
            Self::Fit => "zoom2",
            Self::Magnified => "zoom3",
        }
    }
}

#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameOptions {
    /// First-pickup lessons and object markers, independent of area messages.
    pub training: bool,
    /// Only skippable conversations. Individual scripted lines still run.
    pub dialogue: bool,
    /// Hover at the bottom edge. Explicit gear selection always shows the rows.
    pub show_favorites: bool,
    pub camera_shake: bool,
    pub damage: DamageDisplay,
    pub telekinesis_hints: bool,
    pub system_cursor: bool,
    pub filter_language: bool,
    pub zoom: Zoom,
    // Appended to the settings file after the bindings.
    #[serde(skip)]
    pub frame_rate: FrameRate,
    pub show_errors: bool,
    pub pickups: PickupFilter,
}

/// The local profile supplies this value to its own player's input stream.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PickupFilter(u16);

impl PickupFilter {
    pub fn enabled(self, rule: PickupRule) -> bool {
        self.0 & (1 << rule as u8) == 0
    }

    pub fn toggle(&mut self, rule: PickupRule) {
        self.0 ^= 1 << rule as u8;
    }

    #[cfg(feature = "client")]
    pub(crate) fn valid(self) -> bool {
        self.0 >> PickupRule::ALL.len() == 0
    }
}

impl Default for GameOptions {
    fn default() -> Self {
        Self {
            training: true,
            dialogue: true,
            show_favorites: true,
            camera_shake: true,
            damage: DamageDisplay::Grouped,
            telekinesis_hints: true,
            system_cursor: false,
            filter_language: true,
            zoom: Zoom::default(),
            frame_rate: FrameRate::default(),
            show_errors: false,
            pickups: PickupFilter::default(),
        }
    }
}
