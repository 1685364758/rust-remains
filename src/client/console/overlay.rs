//! Read the two clocks after the fixed loop. No instrumentation runs in the simulation.
use super::UiFont;
use bevy::{prelude::*, ui::FocusPolicy};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Panel(Option<(Entity, Sample)>);

#[derive(Default)]
struct Sample {
    fixed_start: Duration,
    elapsed: Duration,
    longest: Duration,
    frames: u32,
}

impl Sample {
    fn frame(&mut self, delta: Duration, fixed: &Time<Fixed>) -> Option<String> {
        self.elapsed += delta;
        self.longest = self.longest.max(delta);
        self.frames += 1;
        if self.elapsed < Duration::from_millis(500) {
            return None;
        }
        // A frame can contain any number of completed ticks, including zero
        // while the prompt pauses virtual time.
        let ticks = (fixed.elapsed() - self.fixed_start).div_duration_f64(fixed.timestep());
        let seconds = self.elapsed.as_secs_f64();
        let fps = f64::from(self.frames) / seconds;
        let tps = ticks / seconds;
        let avg = 1000. / fps;
        let max = 1000. * self.longest.as_secs_f64();
        *self = Self {
            fixed_start: fixed.elapsed(),
            ..default()
        };
        Some(format!(
            "FPS{fps:7.1}     TPS{tps:7.1}\nAvg{avg:7.1} ms  Max{max:7.1} ms"
        ))
    }
}

impl Panel {
    pub(super) fn show(
        &mut self,
        commands: &mut Commands,
        camera: Entity,
        enabled: bool,
        font: &UiFont,
        delta: Duration,
        fixed: &Time<Fixed>,
    ) {
        if !enabled {
            if let Some((entity, _)) = self.0.take() {
                commands.entity(entity).despawn();
            }
            return;
        }
        if let Some((entity, sample)) = self.0.as_mut() {
            if let Some(text) = sample.frame(delta, fixed) {
                commands.entity(*entity).insert(Text::new(text));
            }
            return;
        }
        let entity = commands
            .spawn((
                UiTargetCamera(camera),
                super::ViewOf(camera),
                Node {
                    position_type: PositionType::Absolute,
                    right: px(12.),
                    bottom: px(42.),
                    padding: UiRect::axes(px(10.), px(6.)),
                    ..default()
                },
                FocusPolicy::Pass,
                GlobalZIndex(999),
                BackgroundColor(Color::srgba(0.005, 0.038, 0.021, 0.85)),
                Text::new("FPS     --     TPS     --\nAvg     -- ms  Max     -- ms"),
                font.prompt(super::FONT),
                TextColor(Color::srgb_u8(108, 247, 146)),
            ))
            .id();
        self.0 = Some((
            entity,
            Sample {
                fixed_start: fixed.elapsed(),
                ..default()
            },
        ));
    }
}
