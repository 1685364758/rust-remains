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

impl Zoom {
    pub const fn next(self) -> Self {
        match self {
            Self::Native => Self::Fill,
            Self::Fill => Self::Fit,
            Self::Fit => Self::Magnified,
            Self::Magnified => Self::Native,
        }
    }

    pub const fn previous(self) -> Self {
        match self {
            Self::Native => Self::Magnified,
            Self::Fill => Self::Native,
            Self::Fit => Self::Fill,
            Self::Magnified => Self::Fit,
        }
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
    pub show_errors: bool,
    pub(crate) disabled_pickups: u16,
}

impl GameOptions {
    pub fn auto_take(&self, rule: PickupRule) -> bool {
        self.disabled_pickups & (1 << rule as u8) == 0
    }

    pub fn toggle_auto_take(&mut self, rule: PickupRule) {
        self.disabled_pickups ^= 1 << rule as u8;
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
            show_errors: false,
            disabled_pickups: 0,
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
fn pickup_rules_are_independent_and_zoom_wraps() {
    let mut options = GameOptions::default();
    assert!(!options.show_errors);
    for rule in PickupRule::ALL {
        assert!(options.auto_take(rule));
        options.toggle_auto_take(rule);
        assert!(!options.auto_take(rule));
    }
    options.toggle_auto_take(PickupRule::AmmoTek);
    for mode in [Zoom::Fit, Zoom::Magnified, Zoom::Native, Zoom::Fill] {
        assert_eq!(options.zoom, mode);
        options.zoom = options.zoom.next();
        assert_eq!(options.zoom.previous(), mode);
    }
    assert_eq!(options.zoom, Zoom::Fit);
}
