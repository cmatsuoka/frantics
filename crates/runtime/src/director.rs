use antics_assets::bmp::BitmapSet;

use crate::ambient::{
    blit_raw, enqueue_copy, enqueue_present, Ambient, AmbientTables, SceneBuildOutcome,
    SceneLayout, SceneModes,
};
use crate::dirty::Rect;
use crate::error::Error;
use crate::framebuffer::{self, Framebuffer};
use crate::host::{self, AssetSource};
use crate::palette;
use crate::render::{self, BlitFlags, BufferId, DrawOp, Render, MODE_PRESENT};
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
    wipe_objects: Option<BitmapSet>,
    ran_playlist: bool,
    rebuilds: u32,
    steps: u32,
    #[cfg(test)]
    wipe_draws: u32,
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
            wipe_objects: None,
            ran_playlist: false,
            rebuilds: 0,
            steps: 0,
            #[cfg(test)]
            wipe_draws: 0,
        })
    }

    /// Runs the startup sequence: palette install, intro background, clock
    /// and actor registration, the sprite-table preload (the scene build's
    /// first call preloads only), and the wipe object table load.
    pub fn init(&mut self, source: &dyn AssetSource, wall: &dyn host::Clock) -> Result<(), Error> {
        self.framebuffer.palette = resource::load_palette(source, "JOHNCAST.PAL")?;
        let intro = resource::load_scene(source, "INTRO.SCR")?;
        scene::compose_backdrop(&mut self.render, &mut self.framebuffer, &intro)?;
        self.render
            .flush(&render::DEFAULT_FLUSH_ORDER, &mut self.framebuffer);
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
        self.wipe_objects = Some(resource::load_bitmap(source, "JOHNWALK.BMP")?);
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
        // The original draws the transition sprite inside its animator
        // call, so only record paths that run the animator refresh it;
        // a step that ends without one lets the sprite vanish.
        let mut animator_sprite = None;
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
            let bare = record.type_id == BARE_SCENE_CHANGE;
            if record.is_armed() {
                // The armed bit means "not running": while it is set the
                // record waits at its gate and only the transition animator
                // advances the scene/band toward the request.
                let satisfied = self.scheduler.request(record.gate_scene, record.gate_band);
                if satisfied {
                    self.scheduler.set_running(index, true);
                    if bare {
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
                    }
                }
                if !satisfied || bare {
                    animator_sprite = self.scheduler.tick_wipe(&mut self.master);
                }
                break;
            }
            if bare {
                animator_sprite = self.scheduler.tick_wipe(&mut self.master);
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
        if let Some(entry) = animator_sprite {
            self.draw_wipe(entry)?;
        }
        // The holiday overlay paints over the transition sprite in the
        // original frame order, so it must be drawn after the wipe draw.
        self.ambient.holiday_pass(&mut self.render, false)?;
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
        // The builder folds each accepted record's flags into the scene
        // modes; replay the same fold order so the layout and the per-tick
        // passes see the show's configuration from the start.
        for &(flags, state) in self.scheduler.folded_flags() {
            self.ambient.apply_gag_flags(flags, state);
        }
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

    /// Draws the wipe row's curtain sprite: the row table's `obj_index`
    /// selects a frame of the shared wipe object table, positioned at the
    /// scene origin plus the entry offset. The sprite composites over the
    /// object layer with the detail pass run over the full frame rect.
    /// While the entry stays selected it is redrawn on every step that
    /// runs the transition animator (the paths where the original calls
    /// it): each draw publishes the freshly blitted region immediately
    /// and schedules a second publish one flush later, then restores the
    /// object layer from the background underlay — so the sprite stays
    /// continuously on screen while the animator runs and the restored
    /// underlay is published only one step after drawing stops, which is
    /// what makes it disappear once a gag body (or any other step that
    /// skips the animator) stops refreshing it.
    fn draw_wipe(&mut self, entry: WipeEntry) -> Result<(), Error> {
        #[cfg(test)]
        {
            self.wipe_draws = self.wipe_draws.wrapping_add(1);
        }
        let Some(objects) = self.wipe_objects.as_ref() else {
            return Ok(());
        };
        // The original only NULL-tests the entry; out-of-range indices
        // usually read zero and draw nothing, so a bounds skip matches.
        let Some(frame) = objects.frames.get(entry.obj_index as usize) else {
            return Ok(());
        };
        let origin = self.ambient.scene_origin;
        let x = origin.0 + i32::from(entry.dx);
        let y = origin.1 + i32::from(entry.dy);
        let flags = BlitFlags {
            mirror_x: entry.mirror,
            ..BlitFlags::default()
        };
        let rect = Rect::new(x, y, i32::from(frame.width), i32::from(frame.height));
        let _ = blit_raw(&mut self.render, BufferId::Shown, frame, x, y, flags);
        self.ambient
            .detail_at(&mut self.render, BufferId::Shown, rect, false);
        enqueue_present(&mut self.render, rect)?;
        self.render.enqueue(
            DrawOp {
                rect,
                source: BufferId::Shown,
                dest: BufferId::Compose,
                mode: MODE_PRESENT,
            },
            1,
        )?;
        enqueue_copy(
            &mut self.render,
            rect,
            BufferId::Background,
            BufferId::Shown,
        )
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

    pub fn last_layout(&self) -> Option<&SceneLayout> {
        self.ambient.last_layout()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ambient::Backdrop;
    use crate::corpus;
    use crate::host::{Date, Hm};
    use crate::schedule::time_seed;
    use crate::visual;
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
        boot_at(Hm::new(14, 45))
    }

    fn boot_at(hm: Hm) -> (Archive, FixedWall, Runtime) {
        let archive = load_archive();
        let wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm,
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
        // The first record is a gag; the transition animator does not run
        // while a gag body executes, so the seeded band stays put.
        assert_eq!((runtime.scene(), runtime.band()), (4, 2));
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
    fn record_flags_fold_into_the_scene_modes_during_the_build() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        // The builder folds each accepted record's flags and state into the
        // scene modes before the layout: the playlist's record 3 carries
        // flag 0x0200 (layout variant 0) and record 77 state 0x10.
        assert_eq!(runtime.scene_modes().layout_variant, Some(0));
        assert_eq!(runtime.scene_modes().placement_mask, 2);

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
        // Activation leaves the folded modes alone.
        assert_eq!(runtime.scene_modes().layout_variant, Some(0));
        assert_eq!(runtime.scene_modes().placement_mask, 2);
        assert!((COOLDOWN_MIN..=COOLDOWN_MIN + COOLDOWN_RANGE - 1).contains(&runtime.cooldown()));
    }

    fn dump(runtime: &Runtime, name: &str) {
        let framebuffer = runtime.framebuffer();
        let image = visual::Image {
            width: u32::from(framebuffer.width),
            height: u32::from(framebuffer.height),
            pixels: &framebuffer.pixels,
            palette: &framebuffer.palette,
        };
        let encoded = visual::encode_bmp(&image).unwrap();
        let path = visual::write_bmp("m3", name, &image).unwrap();
        assert_eq!(visual::read(&path).unwrap(), encoded);
        visual::write_ppm("m3", name, &image).unwrap();
    }

    #[test]
    fn curtain_sprites_draw_into_the_framebuffer() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let objects = runtime.wipe_objects.as_ref().expect("wipe table loaded");
        assert!(
            objects.frames.len() > 32,
            "the wipe object table covers every shipped obj_index"
        );
        let index = objects
            .frames
            .iter()
            .position(|frame| frame.pixels.iter().any(|&pixel| pixel != 0))
            .expect("some visible frame");
        let frame = &objects.frames[index];
        let (frame_width, frame_height) = (i32::from(frame.width), i32::from(frame.height));
        // Anchor the entry at a fixed on-canvas point regardless of origin.
        let origin = runtime.ambient.scene_origin;
        let entry = WipeEntry {
            obj_index: index as u16,
            mirror: false,
            dx: (320 - origin.0) as i16,
            dy: (240 - origin.1) as i16,
        };

        let framebuffer = runtime.framebuffer_mut();
        framebuffer.dirty_clear();
        framebuffer.pixels.fill(0);
        let before = framebuffer.pixels.clone();

        runtime.draw_wipe(entry).unwrap();
        let Runtime {
            render,
            framebuffer,
            ..
        } = &mut runtime;
        render.flush(&render::DEFAULT_FLUSH_ORDER, framebuffer);
        assert_ne!(
            framebuffer.pixels, before,
            "curtain sprite changed the framebuffer"
        );
        assert!(
            !framebuffer.dirty.is_empty(),
            "curtain sprite marked dirty rects"
        );

        // Queued ops clip to 8-pixel byte columns; mirror that for the
        // region checks below.
        let cols_start = ((320i32 >> 3) << 3) as usize;
        let cols_width = (((320 & 7) + frame_width + 7) >> 3) << 3;
        let cols_end = (cols_start as i32 + cols_width).min(640) as usize;
        let rows = 240usize..(240 + frame_height).min(480) as usize;
        {
            let shown = render.buffers.get(BufferId::Shown);
            let background = render.buffers.get(BufferId::Background);
            for row in rows.clone() {
                let start = row * 640;
                assert_eq!(
                    &shown[start + cols_start..start + cols_end],
                    &background[start + cols_start..start + cols_end],
                    "object layer restored from the underlay (row {row})"
                );
            }
        }

        // The delayed present publishes the restored region one flush later.
        render.flush(&render::DEFAULT_FLUSH_ORDER, framebuffer);
        let background = render.buffers.get(BufferId::Background);
        for row in rows {
            let start = row * 640;
            assert_eq!(
                &framebuffer.pixels[start + cols_start..start + cols_end],
                &background[start + cols_start..start + cols_end],
                "restored region published on the next flush (row {row})"
            );
        }
    }

    #[test]
    fn m3_intro_background_dumps_after_startup() {
        let (archive, _wall, runtime) = boot();
        let intro = resource::load_scene(&TestSource(&archive), "INTRO.SCR").unwrap();
        assert_eq!((intro.width, intro.height), (640, 480));
        assert!(!runtime.framebuffer().dirty.is_empty());
        assert_eq!(runtime.framebuffer().pixels, intro.pixels);
        dump(&runtime, "intro");
    }

    #[test]
    fn m3_scene_build_dumps_day_and_night() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        assert_eq!(runtime.rebuild_count(), 1);
        let layout = runtime.last_layout().expect("scene laid out");
        assert!(
            matches!(&layout.backdrop, Backdrop::Movie(name) if name.starts_with("OCEAN")),
            "daytime backdrop: {:?}",
            layout.backdrop
        );
        dump(&runtime, "scene-day");

        // The evening half-hour slot (>= 12) always takes NIGHT.SCR.
        let night_hm = (0..24u8)
            .flat_map(|hour| [0, 30].map(move |minute| Hm::new(hour, minute)))
            .find(|hm| time_seed(*hm, 900) >= 12)
            .expect("some half-hour lands in an evening slot");
        let (archive, mut wall, mut runtime) = boot_at(night_hm);
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        let layout = runtime.last_layout().expect("scene laid out");
        assert_eq!(layout.backdrop, Backdrop::Movie(String::from("NIGHT.SCR")));
        dump(&runtime, "scene-night");
    }

    #[test]
    fn m3_mid_wipe_transition_dumps() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let mut ticks = 0;
        while !(runtime.scene() != runtime.base_scene() && runtime.wipe_active()) && ticks < 4_000 {
            advance(&mut runtime, &source, &mut wall, 50);
            ticks += 1;
        }
        assert!(
            runtime.scene() != runtime.base_scene() && runtime.wipe_active(),
            "reached a live transition after {ticks} ticks"
        );
        dump(&runtime, "mid-wipe");
    }

    /// Compares the selected wipe sprite's rect between the presented
    /// framebuffer and the background underlay: a difference means the
    /// sprite is on screen, full equality means the delayed restore
    /// published and it vanished.
    fn wipe_sprite_on_screen(runtime: &Runtime) -> Option<bool> {
        let entry = runtime.scheduler.active_sprite()?;
        let frame = runtime
            .wipe_objects
            .as_ref()?
            .frames
            .get(entry.obj_index as usize)?;
        let (origin_x, origin_y) = runtime.ambient.scene_origin;
        let x = (origin_x + i32::from(entry.dx)).max(0);
        let y = (origin_y + i32::from(entry.dy)).max(0);
        let cols_start = ((x >> 3) << 3) as usize;
        let cols_width = (((x & 7) + i32::from(frame.width) + 7) >> 3) << 3;
        let cols_end = (cols_start as i32 + cols_width).min(640) as usize;
        let rows = y as usize..(y + i32::from(frame.height)).min(480) as usize;
        let background = runtime.render.buffers.get(BufferId::Background);
        let mut differs = false;
        for row in rows {
            let start = row * 640;
            for col in cols_start..cols_end {
                if runtime.framebuffer.pixels[start + col] != background[start + col] {
                    differs = true;
                }
            }
        }
        Some(differs)
    }

    #[test]
    fn transition_sprite_vanishes_when_a_gag_body_takes_over() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);

        // Mid-transition the animator path runs every step, so the last
        // selected entry is drawn and published on screen.
        let mut ticks = 0;
        loop {
            assert!(ticks < 8_000, "reached a gate-wait transition");
            ticks += 1;
            let draws_before = runtime.wipe_draws;
            advance(&mut runtime, &source, &mut wall, 50);
            let waiting = !runtime.record_running() && runtime.wipe_active();
            if waiting {
                assert!(
                    runtime.wipe_draws > draws_before,
                    "sprite drawn while the animator runs"
                );
                let visible = wipe_sprite_on_screen(&runtime).expect("selected entry has a frame");
                assert!(visible, "sprite visible while the animator runs");
                break;
            }
        }

        // Once a gag body (which the original's animator call skips)
        // owns the record, the draw path stops refreshing the frozen
        // pose: the delayed restore publishes the underlay one step
        // later and the sprite disappears instead of standing on until
        // the next transition jumps it elsewhere.
        let mut gag_ticks = 0;
        let mut draws_at_gag_start = None;
        loop {
            assert!(ticks < 16_000, "reached a running gag with a stale entry");
            ticks += 1;
            advance(&mut runtime, &source, &mut wall, 50);
            let gag_running = runtime.record_running()
                && runtime
                    .current_record()
                    .is_some_and(|record| record.type_id != BARE_SCENE_CHANGE)
                && runtime.wipe_active();
            if gag_running {
                gag_ticks += 1;
                draws_at_gag_start.get_or_insert(runtime.wipe_draws);
                if gag_ticks == 3 {
                    break;
                }
            }
        }
        assert_eq!(
            runtime.wipe_draws,
            draws_at_gag_start.unwrap(),
            "gag body steps never redraw the wipe sprite"
        );
        let visible = wipe_sprite_on_screen(&runtime).expect("selected entry has a frame");
        assert!(
            !visible,
            "the delayed restore publishes the underlay so the sprite vanishes"
        );
    }
}
