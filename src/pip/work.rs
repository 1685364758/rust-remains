//! The current station is available only for this visit to the Pip-Buck.
//! Plans are reusable inventory items. Missing materials never hide a recipe.
use super::*;
use crate::pip_data::Recipe;
use std::time::Duration;

#[derive(Clone, Copy)]
pub enum WorkAt {
    Station(Entity),
    Portable(Id),
}

impl crate::room::Object {
    pub(crate) fn craft_station(&self) -> Option<CraftStation> {
        if self.kind != crate::room::Kind::Station {
            return None;
        }
        match self.all_action.as_str() {
            "stove" => Some(CraftStation::Stove),
            "lab" => Some(CraftStation::Lab),
            "work" => Some(CraftStation::Workbench),
            _ => None,
        }
    }
}

#[cfg(feature = "coop")]
/// Execute a recipe in the player's active room without opening a menu.
pub fn craft(world: &mut World, player: Entity, at: WorkAt, recipe: usize) -> Option<(Id, u32)> {
    world
        .run_system_cached_with(make, (player, at, recipe))
        .unwrap()
}

#[cfg(feature = "coop")]
fn make(
    In((actor, at, recipe)): In<(Entity, WorkAt, usize)>,
    mut players: Query<(&PlayerId, &Player, &mut Inventory, &Vitals, &mut Focus)>,
    props: Query<crate::play::TargetBody>,
    c: ItemData,
    story: Res<StoryState>,
    clock: Res<Time<Real>>,
    items: MessageWriter<crate::play::ItemTaken>,
    triggers: MessageWriter<crate::play::Trigger>,
) -> Option<(Id, u32)> {
    let (&owner, player, mut bag, stats, mut focus) = players.get_mut(actor).ok()?;
    if !can_manage(owner, &bag, stats, &story) {
        return None;
    }
    let station = at.resolve(&c, &props, owner, Some(player), &bag)?;
    let product = station.make(&c, recipe, &mut bag, stats, &mut focus, clock.elapsed())?;
    report_items(owner, [product], (&c.catalog, &c.data), items, triggers);
    Some(product)
}

impl WorkAt {
    pub(super) fn resolve(
        self,
        c: &ItemData,
        props: &Query<crate::play::TargetBody>,
        owner: PlayerId,
        approaching: Option<&Player>,
        bag: &Inventory,
    ) -> Option<CraftStation> {
        match self {
            Self::Station(entity) => c.service(props, entity, approaching)?.craft_station(),
            Self::Portable(id) => {
                if bag.quantity(id) == 0 || c.journey.in_combat(owner) {
                    return None;
                }
                match c.data.item_use(&c.catalog, id, SelectionSource::Ordinary).1 {
                    ItemUse::Station(station) => Some(station),
                    _ => None,
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Station {
    pub at: Option<CraftStation>,
    pub source: Option<WorkAt>,
    pub page: u8,
    pub recipes: Vec<usize>,
    pub jobs: Vec<Job>,
}

pub(super) struct Job {
    pub id: Id,
    pub task: Task,
}

pub(super) enum Task {
    UpgradeWeapon { recipe: usize, variant: Id },
    UpgradeArmor { material: Id, count: u32 },
    Repair { material: Id, repair: Repair },
}

pub(super) struct Repair {
    pub max: f32,
    pub points: f32,
}

impl Task {
    pub fn part(&self) -> Option<(Id, u32)> {
        match *self {
            Self::UpgradeWeapon { .. } => None,
            Self::UpgradeArmor { material, count } => Some((material, count)),
            Self::Repair { material, .. } => Some((material, 1)),
        }
    }
}

impl Recipe {
    pub(super) fn meets_skill(&self, stats: &Vitals) -> bool {
        stats.progress.rank(&self.skill) >= self.rank
    }

    pub(super) fn materials<'a>(
        &'a self,
        catalog: &'a Catalog,
    ) -> impl Iterator<Item = (Id, u32)> + 'a {
        self.ingredients.iter().map(|(key, n)| {
            let id = catalog
                .find(Kind::Item, key, 0)
                .expect("compiled recipe item");
            (id, *n)
        })
    }

    fn check(&self, c: &ItemData, bag: &Inventory, stats: &Vitals, focus: &mut Focus) -> bool {
        if !self.meets_skill(stats) {
            focus.reward(
                "info/needSkill",
                format!("eff/{}", self.skill),
                self.rank.into(),
            );
            return false;
        }
        // PipPageWork.checkScheme also uses stored components at field
        // workbenches. Equipment, plans and ordinary item use stay local.
        if self
            .materials(&c.catalog)
            .any(|(id, n)| bag.materials(id) < n)
        {
            focus.notify("info/noMaterials");
            return false;
        }
        true
    }

    fn spend(&self, c: &ItemData, bag: &mut Inventory) {
        for (id, n) in self.materials(&c.catalog) {
            bag.spend_material(id, n);
        }
    }

    pub(super) fn display_id(&self, catalog: &Catalog) -> Id {
        catalog
            .find(self.kind, &self.product, 0)
            .expect("compiled product")
    }

    pub(super) fn output_id(&self, catalog: &Catalog) -> Id {
        catalog
            .find(self.output, &self.product, 0)
            .expect("compiled output")
    }
}

impl Station {
    pub fn tabs(&self) -> std::ops::RangeInclusive<u8> {
        match self.at {
            Some(CraftStation::Workbench) => 1..=3,
            Some(CraftStation::PortableRepair) => 3..=3,
            _ => 1..=1,
        }
    }

    fn job(&self, c: &Content, bag: &Inventory, stats: &Vitals, id: Id) -> Option<Job> {
        let def = c.catalog.get(id);
        let level = bag.armor_level(id);
        let item = |key: &str| c.catalog.find(Kind::Item, key, 0);
        if self.page == 2 && self.at == Some(CraftStation::Workbench) {
            if def.role.kind() == Kind::Weapon {
                // PipPageWork, page 2: an owned craft weapon is itself
                // sufficient to attempt an upgrade. No second plan is spent.
                if def.variant != 0 || c.entry(id).skill != 3 || bag.owned_variant(id) != Some(id) {
                    return None;
                }
                let variant = c.catalog.find(Kind::Weapon, &def.name, 1)?;
                let recipe = c
                    .data
                    .recipes
                    .iter()
                    .position(|r| r.output == Kind::Weapon && r.product == def.name.as_ref())?;
                return Some(Job {
                    id,
                    task: Task::UpgradeWeapon { recipe, variant },
                });
            }
            if level >= stats.bonuses.value("maxArmorLvl", 0.) as u8 {
                return None;
            }
            let next = c.data.armor_for(def, level + 1)?;
            return Some(Job {
                id,
                task: Task::UpgradeArmor {
                    material: item(&next.component)?,
                    count: next.upgrade_parts,
                },
            });
        }
        if self.page != 3 || !self.tabs().contains(&3) {
            return None;
        }
        let multiplier = stats.parameter("repairMult");
        let (hp, max, material, points) = if matches!(c.entry(id).pet_info(), Some(Pet::Owl)) {
            if bag.quantity(id) == 0 {
                return None;
            }
            let owl = stats.pet_stats(Pet::Owl);
            (owl.hp, owl.max_hp, item("scrap")?, 100. * multiplier)
        } else {
            let (hp, max) = bag.repair_condition(&c.catalog, &c.data, id)?;
            let base = max as f32 * multiplier;
            let (material, points) = if let Some(a) = c.data.armor_for(def, level) {
                if a.und || a.norep {
                    return None;
                }
                (item(&a.component)?, base / a.repair_parts as f32)
            } else {
                (item("frag")?, base * c.entry(id).repair_eff * 0.25)
            };
            (hp as f32, max as f32, material, points)
        };
        (hp < max && points >= 1.).then_some(Job {
            id,
            task: Task::Repair {
                material,
                repair: Repair { max, points },
            },
        })
    }

    pub fn apply(
        &self,
        c: &Content,
        id: Id,
        bag: &mut Inventory,
        stats: &mut Vitals,
        focus: &mut Focus,
    ) -> bool {
        // Re-evaluate the target level and cost before every click.
        let Some(job) = self.job(c, bag, stats, id) else {
            if self.page == 3 {
                focus.notify("info/noRepair");
            }
            return false;
        };
        if let Task::UpgradeWeapon { recipe, variant } = job.task {
            let plan = &c.data.recipes[recipe];
            if !plan.check(c, bag, stats, focus) || !bag.upgrade_weapon(&c.catalog, id, variant) {
                return false;
            }
            plan.spend(c, bag);
            focus.notify("info/created").item = Some(variant);
            return true;
        }
        let Some((part, count)) = job.task.part() else {
            return false;
        };
        if bag.quantity(part) + if c.room.base { bag.stored(part) } else { 0 } < count {
            focus.notify("info/noMaterials");
            return false;
        }
        if let Task::Repair { repair, .. } = job.task {
            let repaired = match c.entry(id).pet_info() {
                Some(Pet::Owl) => stats.heal_pet(Pet::Owl, repair.points),
                _ => bag.repair_gear(&c.catalog, &c.data, id, repair.points as u32),
            };
            if !repaired {
                return false;
            }
            if c.entry(id).kind == Kind::Weapon {
                let notice = focus.notify("info/repairWeapon");
                notice.item = Some(id);
                notice.value = bag.durability(id).map(|hp| (hp * 100.).round() as u32);
            }
        } else {
            if !bag.upgrade_armor(id) {
                return false;
            }
            focus.notify("info/upArmor");
        }
        bag.spend_material(part, count);
        true
    }

    pub fn refresh(&mut self, c: &Content, bag: &Inventory, stats: &Vitals) {
        self.recipes.clear();
        self.jobs.clear();
        if !self.tabs().contains(&self.page) {
            self.page = *self.tabs().start();
        }
        if self.page != 1 {
            if self.page == 3
                && let Some(id) = c.owned_owl(bag)
                && let Some(job) = self.job(c, bag, stats, id)
            {
                self.jobs.push(job);
            }
            for (id, _) in bag.gear() {
                if let Some(job) = self.job(c, bag, stats, id) {
                    self.jobs.push(job);
                }
            }
            if self.page == 2 {
                self.jobs.sort_by_key(|job| {
                    (
                        matches!(job.task, Task::UpgradeWeapon { .. }),
                        c.entry(job.id).rank,
                    )
                });
            }
            return;
        }
        let Some(station) = self.at else { return };
        let recipes = &c.data.recipes;
        for (i, recipe) in recipes.iter().enumerate() {
            if station.offers(recipe, c, bag) {
                self.recipes.push(i);
            }
        }
        // Keep the source order for tied rows, as in PipPageWork.
        self.recipes.sort_by_key(|&i| {
            let r = &recipes[i];
            (!r.meets_skill(stats), &r.skill, r.rank)
        });
    }
}

impl CraftStation {
    fn offers(self, recipe: &Recipe, c: &ItemData, bag: &Inventory) -> bool {
        let matches = self == recipe.station
            || (self == Self::Workbench && recipe.station == Self::Explosives);
        if !matches || c.count(bag, &recipe.plan) == 0 {
            return false;
        }
        if !recipe.single {
            return true;
        }
        let id = recipe.output_id(&c.catalog);
        match recipe.output {
            Kind::Item => bag.quantity(id) == 0,
            _ => bag.owned_variant(id).is_none(),
        }
    }

    pub(super) fn make(
        self,
        c: &ItemData,
        index: usize,
        bag: &mut Inventory,
        stats: &Vitals,
        focus: &mut Focus,
        now: Duration,
    ) -> Option<(Id, u32)> {
        let recipe = c.data.recipes.get(index)?;
        if !self.offers(recipe, c, bag) || !recipe.check(c, bag, stats, focus) {
            return None;
        }
        let product = recipe.output_id(&c.catalog);
        let count = recipe.yield_count(&stats.progress);
        // Keep the player's current selection, including empty hooves. Only
        // spend materials after the inventory accepts the output.
        if bag
            .take_drop(
                &c.catalog,
                product,
                count,
                1.,
                now,
                SelectionRules {
                    action_blocked: true,
                },
            )
            .is_err()
        {
            focus.notify("info/noAct");
            return None;
        }
        recipe.spend(c, bag);
        let (message, value) = match recipe.output {
            Kind::Weapon => {
                bag.load_crafted_weapon(&c.catalog, &c.data, product);
                ("info/created", None)
            }
            Kind::Armor => ("info/created3", None),
            Kind::Item if c.entry(product).category == "impl" => ("info/created4", None),
            Kind::Item => ("info/created2", Some(bag.quantity(product))),
        };
        let notice = focus.notify(message);
        notice.name = Some(c.key(recipe.display_id(&c.catalog)));
        notice.value = value;
        Some((product, count))
    }
}

// Quest and acquisition readers run in the fixed schedule. Retain every
// craft and purchase while the inventory pauses that schedule.
pub(super) fn rewards(
    mut menu: ResMut<Menu>,
    items: MessageWriter<crate::play::ItemTaken>,
    triggers: MessageWriter<crate::play::Trigger>,
    catalog: Res<Catalog>,
    data: Res<PipData>,
) {
    if menu.received.is_empty() {
        return;
    }
    report_items(
        menu.owner,
        menu.received.drain(..),
        (&catalog, &data),
        items,
        triggers,
    );
}

pub(super) fn report_items(
    owner: crate::play::PlayerId,
    received: impl IntoIterator<Item = (Id, u32)>,
    (catalog, data): (&Catalog, &PipData),
    mut items: MessageWriter<crate::play::ItemTaken>,
    mut triggers: MessageWriter<crate::play::Trigger>,
) {
    for (id, count) in received {
        let entry = data.entry(catalog.get(id));
        if entry.category == "impl" {
            triggers.write(crate::play::Trigger::Take(entry.id.clone(), owner));
        }
        items.write(crate::play::ItemTaken {
            owner,
            id,
            count,
            feet: None,
        });
    }
}
