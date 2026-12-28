use super::*;

#[test]
fn settings_share_one_file_and_command_line_language_is_temporary() {
    use crate::{
        client::Settings,
        input::{Action, Bindings, InputButton, rebind},
        options::{GameOptions, PickupRule, Zoom},
        sound::{Channel, Mix},
    };
    let user = std::env::temp_dir().join(format!("remains-settings-{:x}", fastrand::u64(..)));
    let path = user.join("settings.pc");
    let mut app = App::new();
    app.init_resource::<Menu>().insert_resource(Files {
        directory: default(),
        language: "en".into(),
    });
    Settings::load(&user).enable(&mut app, &user);
    app.update();
    assert!(!path.exists());

    let world = app.world_mut();
    world.resource_mut::<Menu>().open = true;
    world.resource_mut::<GameOptions>().zoom = Zoom::Native;
    world
        .resource_mut::<GameOptions>()
        .toggle_auto_take(PickupRule::AmmoTek);
    world.resource_mut::<Mix>().set(Channel::Music, 37);
    rebind::assign_slot(
        &mut world.resource_mut::<Bindings>(),
        Action::Dash,
        false,
        Some(InputButton::Key(KeyCode::ControlLeft)),
    )
    .unwrap();
    app.update();
    let during = Settings::load(&user);
    assert_eq!(during.language(), "zh");
    assert_eq!(during.audio.percent(Channel::Music), 37);
    assert_eq!(during.bindings.0, app.world().resource::<Bindings>().0);

    let world = app.world_mut();
    world.resource_mut::<Files>().language = "ru".into();
    world.resource_mut::<Menu>().new_game_appearance.hair = 3;
    world.write_message(AppExit::Success);
    app.update();
    let mut fresh = App::new();
    fresh.init_resource::<Menu>();
    let settings = Settings::load(&user);
    assert_eq!(settings.language(), "ru");
    settings.enable(&mut fresh, &user);
    let game = fresh.world().resource::<GameOptions>();
    assert_eq!(game.zoom, Zoom::Native);
    assert!(!game.auto_take(PickupRule::AmmoTek));
    assert_eq!(fresh.world().resource::<Menu>().new_game_appearance.hair, 3);
    assert_eq!(fresh.world().resource::<Mix>().percent(Channel::Music), 37);
    assert_eq!(fresh.world().resource::<Bindings>().0, during.bindings.0);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(user).unwrap();
}

#[test]
fn advice_cycles_in_numeric_order_past_retired_tips() {
    let mut language = Language::default();
    for (id, text) in [(8, "first"), (9, ""), (10, "last")] {
        language
            .0
            .insert(format!("advice/{id}"), (text.into(), String::new()));
    }
    let mut title = Title::new(&language);
    let mut menu = Menu::default();
    assert_eq!(title.tips, [8, 10]);
    for (right, id) in [(true, 10), (false, 8)] {
        title.choose(Target::Advice, right, &mut menu, &language);
        assert_eq!(title.tips[title.advice], id);
    }
}

#[test]
fn title_continue_and_single_life_are_distinct_start_requests() {
    let lang = Language::default();
    let mut title = Title::new(&lang);
    let mut menu = Menu::default();
    menu.install_saves(default());
    assert!(draw::home_buttons(Some(7)).map(|(_, target)| target).eq([
        Target::Slot(7),
        Target::Load,
        Target::New,
        Target::Options,
        Target::About
    ]));
    title.choose(Target::New, false, &mut menu, &lang);
    assert!(title.page == Page::New && title.game.difficulty == 2);
    title.choose(Target::Option(1), false, &mut menu, &lang);
    title.choose(Target::Confirm, false, &mut menu, &lang);
    assert!(title.page == Page::Hardcore && title.pending.is_none());
    title.choose(Target::Slot(0), false, &mut menu, &lang);
    assert!(title.pending.is_none());
    title.choose(Target::Slot(10), false, &mut menu, &lang);
    assert!(title.page == Page::Prologue && title.pending.is_none());
    title.choose(Target::Confirm, false, &mut menu, &lang);
    assert!(matches!(
        title.pending,
        Some((Start::New(NewGame { slot: Some(10), .. }), _))
    ));
}

#[test]
fn title_editor_has_reversible_changes_and_wrapping_styles() {
    let lang = Language::default();
    let mut title = Title::new(&lang);
    let mut menu = Menu::default();
    title.choose(Target::New, false, &mut menu, &lang);
    let initial = title.game.appearance;
    for commit in [false, true] {
        for target in [
            Target::Appearance,
            Target::Edit(Control::Style(true, -1)),
            Target::Edit(Control::Streak),
            if commit {
                Target::Confirm
            } else {
                Target::Back
            },
        ] {
            title.choose(target, false, &mut menu, &lang)
        }
        assert!(title.page == Page::New);
        assert_eq!(title.game.appearance != initial, commit);
        assert_eq!(menu.new_game_appearance, title.game.appearance);
    }
    let mut next = Title::new(&lang);
    next.choose(Target::New, false, &mut menu, &lang);
    assert_eq!(next.game.appearance.hair, Appearance::HAIR_STYLES);
}

#[test]
#[ignore = "uses the compiled title, language packs and vector library"]
fn title_panels_build_without_exposing_home_clicks() {
    use bevy::{ecs::system::RunSystemOnce, render::RenderApp};
    let dir = Path::new(crate::content::TEST_ROOT);
    let game = crate::content::test_game();
    let layout: TitleData = game.decode("title").unwrap();
    let (catalog, pip) = game.test_inventory();
    let art = std::fs::read(dir.with_file_name("reference").join("vector.bin")).unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<FlashFill>()
        .init_asset::<Image>()
        .init_asset::<Font>();
    app.insert_sub_app(RenderApp, bevy::app::SubApp::new());
    crate::vector::install(
        &mut app,
        crate::vector::scene::Library::decode(&art).unwrap(),
    )
    .unwrap();
    UiFont::install(&mut app);
    let mut menu = Menu::default();
    menu.install_saves(default());
    app.insert_resource(layout)
        .insert_resource(pip)
        .insert_resource(menu)
        .insert_resource(catalog);
    let world = app.world_mut();
    let window = Window::default();
    let stage = Stage::fit(window.size());
    world.spawn((window, PrimaryWindow));
    for lang in LANGUAGES {
        let language: Language = Pack::language(dir, lang).unwrap().decode("ui").unwrap();
        let mut title = Title::new(&language);
        assert!(!title.game.name.is_empty() && !title.tips.is_empty());
        title.stage = Some(stage);
        world.insert_resource(language);
        world.insert_resource(title);
        let root = world
            .run_system_once(
                |mut commands: Commands,
                 data: Res<crate::pip_data::PipData>,
                 art: Res<Artwork>,
                 font: Res<UiFont>,
                 language: Res<Language>| {
                    loading::draw(&mut commands, &data, &art, &font, &language)
                },
            )
            .unwrap();
        let children = world.get::<Children>(root).unwrap();
        assert_eq!(children.len(), 2);
        assert!(world.get::<ImageNode>(children[0]).is_some());
        assert!(!world.get::<Text>(children[1]).unwrap().0.is_empty());
        world.despawn(root);
        for page in [
            Page::Home,
            Page::New,
            Page::Appearance,
            Page::Load,
            Page::Hardcore,
            Page::About,
        ] {
            world.resource_mut::<Title>().go(page);
            world.run_system_once(draw::refresh).unwrap();
            let t = world.resource::<Title>();
            assert_eq!(
                t.hits.iter().filter(|(_, h)| *h == Target::New).count(),
                usize::from(page == Page::Home)
            );
            assert!(t.hits.iter().any(|(r, h)| r.width() > 0.
                && r.height() > 0.
                && *h
                    == if page == Page::Home {
                        Target::New
                    } else {
                        Target::Back
                    }));
            if page == Page::Home {
                let buttons: Vec<_> = t
                    .hits
                    .iter()
                    .filter_map(|(rect, target)| {
                        if let Target::Language(code) = target {
                            Some((*code, *rect))
                        } else {
                            None
                        }
                    })
                    .collect();
                assert!(buttons.iter().map(|(code, _)| *code).eq(LANGUAGES));
                assert!(buttons.windows(2).all(|p| p[0].1.max.y < p[1].1.min.y));
                let idle = t.hits.iter().find(|(_, h)| *h == Target::New).unwrap().0;
                let bg = world.resource::<Artwork>().load("title/butContGame_active");
                // The same full-width canvas is available before the first
                // mouse event. Hover changes its placement and intensity.
                let intensity = |world: &mut World| {
                    let mut query = world.query::<&MaterialNode<FlashFill>>();
                    let fills = world.resource::<Assets<FlashFill>>();
                    query
                        .iter(world)
                        .filter_map(|node| fills.get(&node.0))
                        .find(|fill| fill.image == bg)
                        .unwrap()
                        .opacity
                };
                assert_eq!(intensity(world), 1.);
                let mut title = world.resource_mut::<Title>();
                title.hover = Target::New;
                title.cursor = Some(idle.center());
                title.changed = true;
                world.run_system_once(draw::refresh).unwrap();
                let t = world.resource::<Title>();
                let active = t.hits.iter().find(|(_, h)| *h == Target::New).unwrap().0;
                assert!(active.max.x > idle.max.x && active.contains(idle.center()));
                assert_eq!(intensity(world), 1.5);
                assert_eq!(
                    world.query::<&glow::Glow>().iter(world).count(),
                    4 + LANGUAGES.len()
                );
                let mut title = world.resource_mut::<Title>();
                title.pressed = Some((Target::New, MouseButton::Left));
                title.changed = true;
                world.run_system_once(draw::refresh).unwrap();
                assert_eq!(intensity(world), 1.5);
                assert!(
                    world
                        .query_filtered::<&TextColor, With<glow::Glow>>()
                        .iter(world)
                        .all(|color| color.0 == Color::WHITE)
                );
            }
        }
        world
            .run_system_once(
                |mut view: PortraitView,
                 mut commands: Commands,
                 art: Res<Artwork>,
                 catalog: Res<crate::catalog::Catalog>,
                 font: Res<UiFont>,
                 language: Res<Language>| {
                    // A missing label would alias the bare body in the cache.
                    let mut character = Appearance::default();
                    let mut images = std::collections::HashSet::new();
                    images.insert(view.outfit(character, None, 1.).0.id());
                    for (_, item) in catalog.entries() {
                        if !matches!(&item.detail, crate::catalog::Detail::Outfit) {
                            continue;
                        }
                        let (image, area, info) = view.outfit(character, Some(&item.name), 1.);
                        assert!(images.insert(image.id()), "missing outfit {}", item.name);
                        let (garment, w, h) = view.garment(&item.name, 1.);
                        assert!(
                            images.insert(garment.id()),
                            "shared stand image {}",
                            item.name
                        );
                        assert!(w > 3. && h > 3., "empty stand image {}", item.name);
                        assert!(
                            area.width() > 0. && area.max.y < info,
                            "cropped outfit {}",
                            item.name
                        );
                    }
                    let mut changed = character;
                    changed.colors[0] ^= 0xff;
                    assert!(images.insert(view.outfit(changed, Some("pip"), 1.).0.id()));
                    let mut editor = Editor::new(character);
                    commands.spawn(Node::default()).with_children(|parent| {
                        view.draw_editor(
                            parent,
                            &mut editor,
                            None,
                            (&font, &art, &language),
                            0.75,
                            0.75,
                        );
                    });
                    // Hit tests and colour rails must stay together when dialVid
                    // moves to the Pip-Buck's page origin.
                    for &(rect, control) in &editor.hits {
                        assert_eq!(editor.hit(rect.center()), Some(control));
                    }
                    assert!(editor.hits.iter().any(|(_, h)| *h == Control::Confirm));
                    assert!(editor.hits.iter().any(|(_, h)| *h == Control::Cancel));
                    assert!(
                        editor
                            .hits
                            .iter()
                            .any(|(_, h)| *h == Control::Preset(0x00ff00))
                    );
                    editor.press(Control::Color(4), &mut character);
                    let red = editor.sliders[0];
                    assert_eq!(editor.hit(red.center()), Some(Control::Channel(0)));
                    assert!(editor.slide(0, red.max.x + 5.));
                    assert_eq!(editor.draft.colors[4], 0xffff00);
                    assert!(editor.press(Control::Cancel, &mut character));
                    assert_eq!(character, Appearance::default());
                },
            )
            .unwrap();
    }
}

#[test]
fn menu_resize_keeps_portraits_and_input_in_their_dialog() {
    for (size, scale) in [
        (vec2(1280., 720.), 0.9),
        (vec2(1920., 1080.), 1.),
        (vec2(2560., 1440.), 4. / 3.),
        (vec2(1600., 1000.), 1.),
    ] {
        let stage = Stage::fit(size);
        assert_eq!(stage.scale, scale);
        let offset = vec2((stage.width - 1280.) * 0.5, stage.height - 800.);
        let face = stage.dialog_offset();
        assert_eq!(face, offset);
        for name in ["dialNew", "dialVid", "dialLoad"] {
            let button = stage.area(&format!("{name}_butOk"), [120., 215., 100., 25.]);
            let cursor = stage.offset + (vec2(170., 227.5) + face) * stage.scale;
            assert!(button.contains(stage.point(cursor)));
        }
    }
}
