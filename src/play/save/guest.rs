//! A guest takes a character into the host's world. Only a manual export
//! combines the updated character with the guest's own campaign again.
use super::*;
use crate::catalog::Id;
use std::borrow::Cow;

/// Keep this component with the actor when moving between rooms.
#[derive(Component)]
pub struct GuestSave {
    world: JourneySave,
    memory: Memory,
    defeats: BTreeMap<String, u32>,
    played: u64,
    joined: Instant,
    hud: bool,
    difficulty: u8,
    medical: bool,
    armor: Option<Id>,
    weapon: Option<Id>,
    story_weapons: Vec<Id>,
}

impl<'a> SaveData<'a> {
    fn from_world(world: &'a World) -> Self {
        Self {
            atlas: world.resource(),
            catalog: world.resource(),
            data: world.resource(),
        }
    }
}

impl GuestSave {
    /// Read either save format without installing its world or claiming a slot.
    pub fn load(
        world: &World,
        path: &Path,
        difficulty: u8,
    ) -> Result<(Self, Vitals, Inventory), String> {
        let resources = SaveData::from_world(world);
        let mut save = resources.read(path).map_err(|e| e.to_string())?;
        save.campaign.allow_coop()?;
        let (mut stats, bag) = resources.restore_player(
            save.character,
            save.campaign,
            save.inventory,
            &mut save.growth,
            std::mem::take(&mut save.memory.vault),
            false,
        )?;
        save.growth.pets.restore(&mut stats);
        let mut guest = Self::origin(save.world, &stats, &bag, resources.catalog);
        guest.memory = save.memory;
        guest.defeats = save.growth.defeats;
        guest.hud = save.hud;
        guest.played = save.played;
        Ok(guest.join(stats, bag, difficulty, resources))
    }

    /// Start a new character at camp, with a real single-player world to export.
    pub fn new(
        world: &World,
        setup: NewGame,
        difficulty: u8,
    ) -> Result<(Self, Vitals, Inventory), String> {
        let resources = SaveData::from_world(world);
        let campaign = setup.campaign()?;
        campaign.allow_coop()?;
        let Prepared {
            journey,
            room,
            vision,
            stats,
            bag,
            ..
        } = resources.start(campaign, true)?;
        let base = resources
            .atlas
            .baseline(&room.region, &journey, stats.difficulty)?;
        let world = JourneySave::snapshot_on_entry(&base, &journey, &room, &vision)?;
        let guest = Self::origin(world, &stats, &bag, resources.catalog);
        Ok(guest.join(stats, bag, difficulty, resources))
    }

    fn origin(world: JourneySave, stats: &Vitals, bag: &Inventory, catalog: &Catalog) -> Self {
        Self {
            world,
            memory: default(),
            defeats: default(),
            played: 0,
            joined: Instant::now(),
            hud: true,
            difficulty: stats.difficulty,
            medical: stats.medical,
            armor: bag.worn(),
            weapon: bag.selected(),
            story_weapons: bag
                .gear()
                .filter_map(|(id, _)| catalog.get(id).alicorn_only.then_some(id))
                .collect(),
        }
    }

    fn join(
        self,
        mut stats: Vitals,
        mut bag: Inventory,
        difficulty: u8,
        resources: SaveData<'_>,
    ) -> (Self, Vitals, Inventory) {
        // The host's current scene decides whether to apply the story armor.
        if bag
            .selected()
            .is_some_and(|id| resources.catalog.get(id).alicorn_only)
        {
            bag.stow();
            bag.finish_switch();
        }
        stats.medical = true;
        stats.difficulty = difficulty;
        stats.recalculate(resources.data);
        stats.replenish_for_travel(&bag, resources.catalog, resources.data);
        (self, stats, bag)
    }

    fn equipment<'a>(&self, live: &'a Inventory, resources: SaveData<'_>) -> Cow<'a, Inventory> {
        let catalog = resources.catalog;
        let alicorn = self.world.triggers.contains("alicorn");
        let mut bag = Cow::Borrowed(live);
        // The five finale weapons may remain in a bag even after the form ends.
        for (id, _) in live.gear() {
            if catalog.get(id).alicorn_only && !self.story_weapons.contains(&id) {
                bag.to_mut().hand_over(catalog, resources.data, id);
            }
        }
        if alicorn != live.alicorn() {
            let bag = bag.to_mut();
            bag.set_alicorn(catalog, alicorn);
            if let Some(id) = self.armor.and_then(|id| bag.owned_variant(id)) {
                bag.toggle_armor(catalog, id);
            }
            bag.stow();
            if let Some(id) = self.weapon.and_then(|id| bag.owned_variant(id)) {
                let _ = bag.select(catalog, id, default());
            }
        }
        bag
    }

    fn snapshot(
        &self,
        stats: &Vitals,
        live: &Inventory,
        resources: SaveData<'_>,
    ) -> Result<Save, String> {
        let mut character = Character::snapshot(stats);
        character.medical = self.medical;
        let mut campaign = Campaign::snapshot(stats);
        campaign.difficulty = self.difficulty;
        let bag = self.equipment(live, resources);
        Ok(Save {
            timestamp: timestamp()?,
            played: self
                .played
                .saturating_add(self.joined.elapsed().as_millis() as u64),
            hud: self.hud,
            character,
            campaign,
            inventory: bag.snapshot(resources.catalog),
            world: self.world.clone(),
            growth: Growth::snapshot(stats, &bag, resources.catalog, &self.defeats),
            memory: Memory {
                vault: vault_stacks(&bag, resources.catalog),
                pending_scripts: self.memory.pending_scripts.clone(),
                objectives: self.memory.objectives.clone(),
                notes: self.memory.notes.clone(),
                visited: self.memory.visited.clone(),
                vendors: self.memory.vendors.clone(),
                routes: self.memory.routes.clone(),
            },
        })
    }

    pub fn export(world: &World, player: Entity, path: &Path) -> Result<(), String> {
        if world
            .get_resource::<Storage>()
            .is_some_and(|s| s.numbered_slot(path).is_some())
        {
            return Err("multiplayer export requires a separate file".into());
        }
        let (guest, stats, bag) = world
            .get_entity(player)
            .map_err(|e| e.to_string())?
            .get_components::<(&Self, &Vitals, &Inventory)>()
            .map_err(|e| e.to_string())?;
        if !can_export(stats, world.resource(), world.resource(), world.resource()) {
            return Err("cannot save now".into());
        }
        let resources = SaveData::from_world(world);
        let save = guest.snapshot(stats, bag, resources)?;
        resources.write(path, &save, None)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "../../../tests/unit/play/save/guest.rs"]
mod tests;
