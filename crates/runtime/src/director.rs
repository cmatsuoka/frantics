use crate::ambient::{Ambient, AmbientTables, SceneBuildOutcome, SceneModes};
use crate::error::Error;
use crate::framebuffer::{self, Framebuffer};
use crate::host::{self, AssetSource};
use crate::palette;
use crate::render::{self, Render};
use crate::resource;
use crate::scene;
use crate::schedule::{Recipe, Scheduler, WipeEntry, MASK_ALL};
use crate::settings::Settings;
use crate::sound::SoundQueue;
use crate::tables::Tables;
use crate::time::{self, ActorSink, Master, MASTER_PERIOD_MS, TIMER_PERIOD_MS};

const MASTER_SLOT: usize = 0;
const DIRECTOR_SLOT: usize = 1;
const BARE_SCENE_CHANGE: u8 = 0xFF;
const STING_SOUND_ID: u8 = 25;
const COOLDOWN_MIN: u16 = 180;
const COOLDOWN_RANGE: u16 = 240;

pub struct Runtime {
    settings: Settings,
    scheduler: Scheduler,
    ambient: Ambient,
    render: Render,
    framebuffer: Framebuffer,
    master: Master,
    clock: time::Clock,
    sounds: SoundQueue,
    ran_playlist: bool,
    rebuilds: u32,
    steps: u32,
}

struct Driver<'a> {
    master: &'a mut Master,
    steps: u32,
}

impl ActorSink for Driver<'_> {
    fn fire(&mut self, slot: usize) {
        match slot {
            MASTER_SLOT => self.master.fire(),
            DIRECTOR_SLOT => self.steps = self.steps.wrapping_add(1),
            _ => {}
        }
    }
}

impl Runtime {
    pub fn new(settings: Settings) -> Result<Self, Error> {
        let tables = Tables::with_blob(None)?;
        let scheduler = Scheduler::new(&tables)?;
        let ambient = Ambient::new(AmbientTables::from_tables(&tables)?);
        let sounds = SoundQueue::new(settings.sounds);
        Ok(Self {
            settings,
            scheduler,
            ambient,
            render: Render::new(
                framebuffer::CANVAS_WIDTH as i32,
                framebuffer::CANVAS_HEIGHT as i32,
            ),
            framebuffer: Framebuffer::canvas(palette::ZERO),
            master: Master::default(),
            clock: time::Clock::new(0),
            sounds,
            ran_playlist: false,
            rebuilds: 0,
            steps: 0,
        })
    }

    /// Runs the startup sequence: palette install, intro background, clock
    /// and actor registration, then the sprite-table preload (the scene
    /// build's first call preloads only).
    pub fn init(&mut self, source: &dyn AssetSource, wall: &dyn host::Clock) -> Result<(), Error> {
        self.framebuffer.palette = resource::load_palette(source, "JOHNCAST.PAL")?;
        let intro = resource::load_scene(source, "INTRO.SCR")?;
        scene::compose_backdrop(&mut self.render, &mut self.framebuffer, &intro)?;
        self.clock = time::Clock::new(wall.now_ms());
        self.clock.set_actor(MASTER_SLOT, MASTER_PERIOD_MS);
        self.clock.set_actor(DIRECTOR_SLOT, TIMER_PERIOD_MS);
        self.ambient.scene_build(
            source,
            &self.settings,
            0,
            0,
            self.scheduler.rng_mut(),
            &mut self.render,
            &mut self.framebuffer,
            &mut self.master,
        )?;
        Ok(())
    }

    /// Advances the actor clock to the host's current time and runs every
    /// due director step. Returns bit 0 set when the framebuffer holds
    /// unpresented dirty rectangles.
    pub fn tick(&mut self, source: &dyn AssetSource, wall: &dyn host::Clock) -> Result<u32, Error> {
        let steps = {
            let mut driver = Driver {
                master: &mut self.master,
                steps: 0,
            };
            self.clock.advance(wall.now_ms(), &mut driver);
            driver.steps
        };
        for _ in 0..steps {
            self.director_step(source, wall)?;
        }
        if self.framebuffer.dirty.is_empty() {
            Ok(0)
        } else {
            Ok(1)
        }
    }

    fn director_step(
        &mut self,
        source: &dyn AssetSource,
        wall: &dyn host::Clock,
    ) -> Result<(), Error> {
        self.steps = self.steps.wrapping_add(1);
        // Startup and playlist exhaustion both rebuild before this frame's
        // record work; a mid-step rebuild continues with the fresh record.
        if self.scheduler.current_record().is_none() {
            self.rebuild_show(source, wall)?;
        }
        self.ambient.tick(
            &mut self.render,
            &mut self.framebuffer,
            self.scheduler.rng_mut(),
            &mut self.master,
        )?;
        loop {
            let Some(index) = self.scheduler.current_record() else {
                self.rebuild_show(source, wall)?;
                continue;
            };
            let Some(record) = self.scheduler.recipe(index).copied() else {
                break;
            };
            if self.scheduler.special_record() == Some(index) {
                self.sounds.play(STING_SOUND_ID);
                self.scheduler.consume_special(index);
            }
            if record.is_armed() {
                // The armed bit means "not running": while it is set the
                // record waits at its gate and only the transition animator
                // advances the scene/band toward the request.
                if self.scheduler.request(record.gate_scene, record.gate_band) {
                    self.scheduler.set_running(index, true);
                    if record.type_id == BARE_SCENE_CHANGE {
                        let wait = self
                            .scheduler
                            .rng_mut()
                            .next_below(COOLDOWN_RANGE)
                            .unwrap_or(0);
                        self.master.cooldown = COOLDOWN_MIN + wait;
                        self.scheduler.reset_wipe();
                    } else {
                        // Gags defer their ADS execution; a fixed cooldown
                        // stands in for the not-yet-implemented done test
                        // without drawing shared RNG or touching wipe state.
                        self.master.cooldown = COOLDOWN_MIN;
                        self.ambient.apply_gag_flags(record.flags, record.state);
                    }
                }
                if let Some(entry) = self.scheduler.tick_wipe(&mut self.master) {
                    self.draw_wipe(entry);
                }
                break;
            }
            if let Some(entry) = self.scheduler.tick_wipe(&mut self.master) {
                self.draw_wipe(entry);
            }
            if self.master.cooldown != 0 {
                break;
            }
            let (scene, band) = if record.type_id == BARE_SCENE_CHANGE {
                (record.commit_scene, record.commit_band)
            } else {
                // Gag completion draws committed fallbacks when the record
                // carries none.
                let mut scene = record.commit_scene;
                let mut band = record.commit_band;
                if scene == 0 {
                    scene = ((self.scheduler.rng_mut().next_u16() % 6) + 1) as u8;
                }
                if band == 0 {
                    band = (self.scheduler.rng_mut().next_u16() % 8) as i8;
                }
                (scene, band)
            };
            self.scheduler.commit(scene, band);
            self.scheduler.set_running(index, false);
            if self.scheduler.advance_cursor() {
                break;
            }
            self.ran_playlist = true;
            self.rebuild_show(source, wall)?;
        }
        self.render
            .flush(&render::DEFAULT_FLUSH_ORDER, &mut self.framebuffer);
        Ok(())
    }

    fn rebuild_show(
        &mut self,
        source: &dyn AssetSource,
        wall: &dyn host::Clock,
    ) -> Result<(), Error> {
        self.ambient.apply_gag_flags(MASK_ALL, MASK_ALL);
        let info = self.scheduler.rebuild(
            &mut self.settings,
            wall.time(),
            wall.date(),
            self.ran_playlist,
        )?;
        self.ran_playlist = false;
        self.rebuilds = self.rebuilds.wrapping_add(1);
        loop {
            let outcome = self.ambient.scene_build(
                source,
                &self.settings,
                info.slot,
                info.holiday,
                self.scheduler.rng_mut(),
                &mut self.render,
                &mut self.framebuffer,
                &mut self.master,
            )?;
            if matches!(outcome, SceneBuildOutcome::Built(_)) {
                break;
            }
        }
        Ok(())
    }

    fn draw_wipe(&mut self, _entry: WipeEntry) {
        // The curtain sprite needs the wipe object table and its anchor,
        // resolved separately; band and scene state already advanced here.
    }

    pub fn framebuffer(&self) -> &Framebuffer {
        &self.framebuffer
    }

    pub fn framebuffer_mut(&mut self) -> &mut Framebuffer {
        &mut self.framebuffer
    }

    pub fn render_mut(&mut self) -> &mut Render {
        &mut self.render
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    pub fn sounds(&self) -> &SoundQueue {
        &self.sounds
    }

    pub fn playlist(&self) -> &[usize] {
        self.scheduler.playlist()
    }

    pub fn record(&self, index: usize) -> Option<Recipe> {
        self.scheduler.recipe(index).copied()
    }

    pub fn cursor(&self) -> usize {
        self.scheduler.cursor()
    }

    pub fn scene(&self) -> u8 {
        self.scheduler.scene()
    }

    pub fn band(&self) -> u8 {
        self.scheduler.band()
    }

    pub fn base_scene(&self) -> u8 {
        self.scheduler.base_scene()
    }

    pub fn pending_band(&self) -> Option<i8> {
        self.scheduler.pending_band()
    }

    pub fn wipe_active(&self) -> bool {
        self.scheduler.active_sprite().is_some()
    }

    pub fn current_record(&self) -> Option<Recipe> {
        self.scheduler
            .current_record()
            .and_then(|index| self.scheduler.recipe(index))
            .copied()
    }

    pub fn record_running(&self) -> bool {
        self.scheduler
            .current_record()
            .and_then(|index| self.scheduler.recipe(index))
            .is_some_and(|record| !record.is_armed())
    }

    pub fn frame_counter(&self) -> u32 {
        self.master.frame_counter
    }

    pub fn cooldown(&self) -> u16 {
        self.master.cooldown
    }

    pub fn rebuild_count(&self) -> u32 {
        self.rebuilds
    }

    pub fn step_count(&self) -> u32 {
        self.steps
    }

    pub fn scene_modes(&self) -> &SceneModes {
        &self.ambient.modes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus;
    use crate::host::{Date, Hm};
    use antics_assets::archive::Archive;

    struct TestSource<'a>(&'a Archive);

    impl AssetSource for TestSource<'_> {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0.get(name).map(|record| record.payload.as_slice())
        }
    }

    struct FixedWall {
        now: u32,
        date: Date,
        hm: Hm,
    }

    impl host::Clock for FixedWall {
        fn now_ms(&self) -> u32 {
            self.now
        }

        fn date(&self) -> Date {
            self.date
        }

        fn time(&self) -> Hm {
            self.hm
        }
    }

    fn load_archive() -> Archive {
        let map = corpus::read("RESOURCE.MAP");
        let data = corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    fn shipped_settings() -> Settings {
        Settings {
            start_time: 900,
            num_days: 1,
            introduction: 1,
            current_year: 2021,
            current_month: 5,
            current_day: 10,
            ..Settings::default()
        }
    }

    fn boot() -> (Archive, FixedWall, Runtime) {
        let archive = load_archive();
        let wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm: Hm::new(14, 45),
        };
        let mut runtime = Runtime::new(shipped_settings()).unwrap();
        runtime.init(&TestSource(&archive), &wall).unwrap();
        // The first advance resyncs the actor clock without firing.
        runtime.tick(&TestSource(&archive), &wall).unwrap();
        assert_eq!(runtime.rebuild_count(), 0);
        assert_eq!(runtime.step_count(), 0);
        (archive, wall, runtime)
    }

    fn advance(runtime: &mut Runtime, source: &TestSource, wall: &mut FixedWall, delta: u32) {
        wall.now = wall.now.wrapping_add(delta);
        runtime.tick(source, wall).unwrap();
    }

    #[test]
    fn first_ticks_rebuild_the_pinned_show() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        assert!(!runtime.framebuffer().dirty.is_empty());

        advance(&mut runtime, &source, &mut wall, 50);
        assert_eq!(runtime.rebuild_count(), 1);
        assert_eq!(runtime.step_count(), 2);
        assert_eq!(runtime.frame_counter(), 4);
        assert_eq!(
            runtime.playlist(),
            &[30, 3, 17, 77, 54, 54, 54, 54, 54, 74, 28, 51, 5, 6, 34, 65, 24]
        );
        assert_eq!((runtime.scene(), runtime.band()), (4, 1));
        assert_eq!(runtime.cursor(), 0);
        assert!(runtime.record_running());
        assert!((COOLDOWN_MIN..=COOLDOWN_MIN + COOLDOWN_RANGE - 1).contains(&runtime.cooldown()));
        assert!(runtime.framebuffer().dirty.len() >= 1);
    }

    #[test]
    fn master_and_director_cadence_follow_the_timer_slots() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);

        advance(&mut runtime, &source, &mut wall, 50);
        assert_eq!((runtime.frame_counter(), runtime.step_count()), (4, 2));

        advance(&mut runtime, &source, &mut wall, 16);
        assert_eq!((runtime.frame_counter(), runtime.step_count()), (5, 2));

        advance(&mut runtime, &source, &mut wall, 34);
        assert_eq!((runtime.frame_counter(), runtime.step_count()), (7, 3));
        assert_eq!(runtime.rebuild_count(), 1);
    }

    #[test]
    fn records_complete_in_order_and_commit_their_follow_ups() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        assert!(runtime.record_running());

        let playlist = runtime.playlist().to_vec();
        let mut prev_cursor = runtime.cursor();
        let mut completed = 0;
        let mut ticks = 0;
        while runtime.cursor() < 5 && ticks < 2_000 {
            let index = playlist[prev_cursor];
            let record = runtime.record(index).unwrap();
            advance(&mut runtime, &source, &mut wall, 50);
            ticks += 1;
            if runtime.cursor() == prev_cursor {
                continue;
            }
            assert!(
                runtime.record(index).unwrap().is_armed(),
                "record {index} re-arms on completion"
            );
            if record.type_id == BARE_SCENE_CHANGE {
                assert_eq!(runtime.scene(), record.commit_scene);
                assert_eq!(runtime.band(), record.commit_band.clamp(0, 7) as u8);
            } else {
                assert!((1..=6).contains(&runtime.scene()), "gag scene fallback");
                assert!(runtime.band() <= 7, "gag band fallback");
            }
            prev_cursor = runtime.cursor();
            completed += 1;
        }
        assert_eq!(runtime.cursor(), 5);
        assert_eq!(completed, 5);
    }

    #[test]
    fn playlist_exhaustion_rebuilds_the_show() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let mut ticks = 0;
        while runtime.rebuild_count() == 1 && ticks < 6_000 {
            advance(&mut runtime, &source, &mut wall, 100);
            ticks += 1;
        }
        assert_eq!(
            runtime.rebuild_count(),
            2,
            "show rebuilds after playlist exhaustion ({ticks} ticks)"
        );
        assert!(!runtime.playlist().is_empty());
        assert_eq!(runtime.cursor(), 0);
    }

    #[test]
    fn gag_records_activate_through_the_stubbed_lifecycle() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let playlist = runtime.playlist().to_vec();
        let target = 3;
        let target_record = runtime.record(playlist[target]).unwrap();
        assert_ne!(target_record.type_id, BARE_SCENE_CHANGE);

        let mut ticks = 0;
        while !(runtime.cursor() == target && runtime.record_running()) && ticks < 4_000 {
            advance(&mut runtime, &source, &mut wall, 50);
            ticks += 1;
        }
        assert_eq!(runtime.cursor(), target);
        assert!(runtime.record_running());
        // The record's state word (0x10) folds into the placement mask on
        // activation, replacing the all-ones default.
        assert_eq!(runtime.scene_modes().placement_mask, 2);
        assert!((COOLDOWN_MIN..=COOLDOWN_MIN + COOLDOWN_RANGE - 1).contains(&runtime.cooldown()));
    }
}
