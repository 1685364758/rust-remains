use super::*;

pub struct Room<'a> {
    pub land: &'a Node,
    pub room: Node,
    pub key: String,
}

const MAPS: &str =
    "rooms_begin rooms_surf rooms_rbl rooms_plant rooms_nio rooms_raiders rooms_stable rooms_core
 rooms_sewer rooms_garages rooms_mane rooms_mtn rooms_way rooms_covert rooms_canter
 rooms_src rooms_minst random_mbase rooms_workshop rooms_hql rooms_post rooms_encl
 rooms_comm rooms_art stable_pi rooms_pis rooms_thunder rooms_grave";

pub(super) fn alternate(land: &Node) -> Result<&'static str> {
    Ok(match land.z("conf") {
        "0" => "2",
        "1" | "3" | "5" | "6" => "1",
        "2" | "4" | "7" | "10" | "11" => "",
        other => bail!("unknown land configuration {other}"),
    })
}
pub fn trial_nodes(land: &Node) -> Vec<&Node> {
    // The base's boss challenges are outside the random floor pool.
    land.named("prob").filter(|_| land.has("rnd")).collect()
}
fn tune(room: &mut Node) {
    // Apply the gameplay adjustments before extracting scenes and scripts.
    match room.attr("name") {
        "sentinels" => room
            .children
            .retain(|n| n.tag != "obj" || n.id() != "termh"),
        "zaput" | "room_2_4" => {
            let maze = room.attr("name") == "zaput";
            for obj in room.children.iter_mut().filter(|n| n.tag == "obj") {
                if maze && obj.attr("uid") == "zaputA1" {
                    obj.set("autoclose", 30 * 60);
                }
                if !maze && obj.id() != "knop1" {
                    continue;
                }
                for step in obj
                    .children
                    .iter_mut()
                    .filter(|n| n.tag == "scr")
                    .flat_map(|n| &mut n.children)
                {
                    if step.attr("act") == "eff"
                        && step.attr("val") == if maze { "disorient" } else { "potion_fly" }
                    {
                        step.set("opt2", if maze { 60 } else { 120 });
                    }
                }
            }
        }
        _ => {}
    }
}
pub fn selection<'a>(cx: &Context, data: &Node, game: &'a Node) -> Result<Vec<Room<'a>>> {
    let ids = |tags: &[&str]| {
        data.children
            .iter()
            .filter(|n| tags.contains(&n.tag.as_str()))
            .map(|n| n.attr("id"))
            .collect::<HashSet<_>>()
    };
    let goods = ids(&["item", "armor", "weapon"]);
    let objects = ids(&["obj", "unit"]);
    let backgrounds = ids(&["back"]);
    let check_item = |n: &Node| -> Result<()> {
        let id = n.attr("id").split('^').next().unwrap();
        ensure!(goods.contains(id), "unknown item {id}");
        Ok(())
    };
    for item in game.named("vendor").flat_map(|n| n.named("buy")) {
        check_item(item)?;
    }
    let read_rooms = |map: &str| -> Result<Vec<Node>> {
        let mut rooms = xml::read(cx.input.join(format!("Rooms/{map}.xml")))?.children;
        rooms.retain(|n| n.tag == "room");
        for room in &mut rooms {
            let name = room.attr("name");
            let mut codes = HashSet::new();
            for obj in room.named("obj") {
                let id = obj.attr("id");
                ensure!(objects.contains(id), "{map}/{name}: unknown object {id}");
                ensure!(
                    codes.insert(obj.attr("code")),
                    "{map}/{name}: duplicate object code"
                );
                for item in obj.named("item") {
                    check_item(item)?;
                }
            }
            for back in room.named("back") {
                let id = back.attr("id");
                ensure!(
                    backgrounds.contains(id),
                    "{map}/{name}: unknown background {id}"
                );
            }
            tune(room);
            for o in room.children.iter_mut().filter(|n| n.tag == "obj") {
                if let Some(npc) = o.get("npc").and_then(|id| game.find("npc", id)) {
                    o.set("allact", npc.attr("inter"));
                    if !npc.attr("name").is_empty() && o.attr("name").is_empty() {
                        o.set("name", npc.attr("name"));
                    }
                }
            }
        }
        Ok(rooms)
    };
    let library = read_rooms("rooms_prob")?;
    let mut selected = vec![];
    for (i, map) in words(MAPS).enumerate() {
        let land = if let Some(by_id) = game.find("land", map) {
            by_id
        } else {
            let mut found = game.named("land").filter(|l| l.attr("file") == map);
            let land = found.next().with_context(|| format!("unknown map {map}"))?;
            ensure!(found.next().is_none(), "ambiguous map {map}");
            land
        };
        let random = land.has("rnd");
        let mut shared = IndexSet::new();
        let prefix = format!("{}/", land.id());
        for mut room in read_rooms(land.attr("file"))? {
            let name = room.attr("name");
            let key = if i == 0 {
                name.to_owned()
            } else {
                format!("{prefix}{name}")
            };
            if random {
                room.set("frame", land.sub("options").or("border", "A"));
                let form = match (land.attr("conf"), room.sub("options").tip()) {
                    ("3", s @ ("roof" | "pass" | "passroof")) => s,
                    ("5", "beg0" | "surf") => "surface",
                    ("4", "beg0") => "approach",
                    _ => "",
                };
                if !form.is_empty() {
                    room.set("form", form.to_owned());
                }
            } else {
                shared.extend(
                    room.named("obj")
                        .map(|o| o.attr("prob"))
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                );
            }
            selected.push(Room { land, room, key });
        }
        let exit = land.attr("exit");
        if random && !exit.is_empty() {
            shared.insert(exit.to_owned());
            if !alternate(land)?.is_empty() {
                shared.insert(format!("{exit}1"));
            }
            shared.extend(trial_nodes(land).into_iter().map(|t| t.id().to_owned()));
        }
        for name in shared {
            let mut room = library
                .iter()
                .find(|r| r.attr("name") == name)
                .with_context(|| format!("missing shared room {name}"))?
                .clone();
            if !random {
                room.set("fixed_trial", &name);
            }
            if let Some(start) = room.find("obj", "player") {
                room.children.push(population::object(
                    "doorout",
                    "return",
                    &[
                        ("uid", "begin"),
                        ("x", start.attr("x")),
                        ("y", start.attr("y")),
                    ],
                ));
            }
            selected.push(Room {
                land,
                room,
                key: format!("{prefix}{name}"),
            });
        }
    }
    Ok(selected)
}

pub fn art_variants(land: &Node, room: &Node) -> Vec<&'static str> {
    let opts = room.sub("options");
    match land.attr("conf") {
        "3" if room.has("frame")
            && !one_of(opts.tip(), "pass passroof roof back")
            && opts.or("backwall", land.sub("options").attr("backwall")) == "tWindows" =>
        {
            vec!["right"]
        }
        "10" => vec!["home"],
        _ if room
            .find("back", "qgraff")
            .is_some_and(|obj| !obj.has("fr")) =>
        {
            vec!["mural"]
        }
        _ => vec![],
    }
}
pub fn open_air(land: &Node, room: &Node) -> bool {
    let opts = room.sub("options");
    (matches!(land.attr("conf"), "3" | "6") && room.has("frame"))
        || opts.has("transpfon")
        || room.attr("form") == "surface"
        || opts.or("backwall", land.sub("options").attr("backwall")) == "sky"
}
pub fn sky_for<'a>(land: &'a Node, room: &'a Node, cutouts: &HashSet<&str>) -> Result<&'a str> {
    let opts = room.sub("options");
    let base = land.sub("options");
    let visible = open_air(land, room)
        || opts.or("backform", base.z("backform")).parse::<i32>()? != 0
        || room.named("back").any(|back| cutouts.contains(back.id()));
    Ok(if visible {
        opts.or("fon", base.attr("fon"))
    } else {
        ""
    })
}
