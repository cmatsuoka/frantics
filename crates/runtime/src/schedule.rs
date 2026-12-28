//! Content-table-driven playlist scheduling and scene transitions.
//!
//! The scheduler picks records from a recipe pool under a cost budget,
//! emits the resulting playlist, and drives the wipe animator that steps
//! between scenes through bands. All selection data lives in the content
//! tables, so an edited pack schedules without engine changes.

use alloc::vec::Vec;

use crate::error::Error;
use crate::host::{Date, Hm};
use crate::rng::Rng;
use crate::settings::Settings;
use crate::tables::{
    Tables, TAG_OPTION_LISTS, TAG_RECIPE_POOL, TAG_SCENE_WIPE_IDS, TAG_TRANSITION_MATRIX,
    TAG_WIPE_PARAMS, TAG_WIPE_ROWS,
};
use crate::time::Master;

/// Scenes are numbered 1..=SCENE_COUNT in the content tables.
pub const SCENE_COUNT: usize = 6;
/// Horizontal strips (0..7) a scene is divided into for wipe steps.
pub const BAND_COUNT: u8 = 8;
/// Number of wipe tables, indexed by wipe id.
pub const WIPE_ID_COUNT: usize = 35;
/// Hard cap on playlist length.
pub const PLAYLIST_MAX: usize = 298;
/// Cost units available for a single playlist build.
pub const BUILDER_BUDGET: i32 = 300;

/// Record state bit: armed (in the current playlist, not yet run).
pub const ARMED: u16 = 0x8000;
/// Scratch bit marking records eligible in the latest selection scan.
pub const ELIGIBLE: u16 = 0x4000;
/// Session-mask sentinel: no modes folded yet, everything compatible.
pub const MASK_ALL: u16 = 0xFFFF;

/// Sentinel word ending an option-list section.
const OPTION_KEY_END: u16 = 0xfff9;
/// Record flag bits naming the selection kinds a record takes part in.
const SPECIAL_KIND: u8 = 0x80;
const PRIMARY_KIND: u8 = 4;
const FIRST_KIND: u8 = 1;
const FILLER_KIND: u8 = 2;

/// One selectable record from the recipe pool. Gates decide the scene and
/// band a record starts in; commits decide where it lands when it finishes.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Recipe {
    /// Unique record id; a zero id terminates the pool.
    pub id: u16,
    /// Relative selection weight.
    pub weight: u8,
    /// Scene/band applied when the record activates.
    pub gate_scene: u8,
    pub gate_band: i8,
    /// Scene/band applied when the record completes.
    pub commit_scene: u8,
    pub commit_band: i8,
    /// Budget units consumed while the record runs.
    pub cost: i8,
    /// Inclusive/exclusive time-slot range the record fits.
    pub slot_lo: i8,
    pub slot_hi: i8,
    /// Story marker value; 0 marks an ordinary record.
    pub special: i8,
    pub flags: u16,
    pub state: u16,
    pub type_id: u8,
    /// Content sub-classification; records with sub_id 0 are never selected.
    pub sub_id: u8,
}

impl Recipe {
    pub fn parse(row: &[u8]) -> Option<Self> {
        if row.len() < 17 {
            return None;
        }
        Some(Self {
            id: u16::from_le_bytes([row[0], row[1]]),
            weight: row[2],
            gate_scene: row[3],
            gate_band: row[4] as i8,
            commit_scene: row[5],
            commit_band: row[6] as i8,
            cost: row[7] as i8,
            slot_lo: row[8] as i8,
            slot_hi: row[9] as i8,
            special: row[10] as i8,
            flags: u16::from_le_bytes([row[11], row[12]]),
            state: u16::from_le_bytes([row[13], row[14]]),
            type_id: row[15],
            sub_id: row[16],
        })
    }

    pub fn is_armed(&self) -> bool {
        self.state & ARMED != 0
    }
}

/// Where a wipe leads: the band it drives toward, and the band and scene it
/// settles on once done.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct WipeParam {
    pub target_band: u8,
    pub post_band: u8,
    pub next_scene: u8,
}

/// One sprite placement step of a wipe.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct WipeEntry {
    /// Object index (low 15 bits of the packed word).
    pub obj_index: u16,
    /// Mirror flag (high bit of the packed word).
    pub mirror: bool,
    /// Pixel offset of the placement.
    pub dx: i16,
    pub dy: i16,
}

/// Decoded scheduling sections of the content tables: recipe pool, scene
/// transition matrix, option lists, and the wipe data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleTables {
    recipes: Vec<Recipe>,
    transition: [u16; SCENE_COUNT * SCENE_COUNT],
    option_lists: Vec<Vec<u16>>,
    wipe_params: Vec<WipeParam>,
    wipe_rows: Vec<Vec<WipeEntry>>,
    scene_wipes: [[u8; 2]; SCENE_COUNT],
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let lo = *data.get(offset)?;
    let hi = *data.get(offset + 1)?;
    Some(u16::from_le_bytes([lo, hi]))
}

impl ScheduleTables {
    /// Validates section sizes and cross-references; any mismatch is an
    /// `InvalidTables` error.
    pub fn from_tables(tables: &Tables) -> Result<Self, Error> {
        let recipes = parse_recipes(
            tables
                .section(TAG_RECIPE_POOL)
                .ok_or(Error::InvalidTables)?,
        )?;
        let transition_bytes = tables
            .section(TAG_TRANSITION_MATRIX)
            .ok_or(Error::InvalidTables)?;
        if transition_bytes.len() != SCENE_COUNT * SCENE_COUNT * 2 {
            return Err(Error::InvalidTables);
        }
        let mut transition = [0u16; SCENE_COUNT * SCENE_COUNT];
        for (index, slot) in transition.iter_mut().enumerate() {
            *slot = read_u16(transition_bytes, index * 2).ok_or(Error::InvalidTables)?;
        }
        let option_lists = parse_option_lists(
            tables
                .section(TAG_OPTION_LISTS)
                .ok_or(Error::InvalidTables)?,
        )?;
        for &list in &transition {
            if list as usize > option_lists.len() {
                return Err(Error::InvalidTables);
            }
        }
        let wipe_params = parse_wipe_params(
            tables
                .section(TAG_WIPE_PARAMS)
                .ok_or(Error::InvalidTables)?,
        )?;
        let wipe_rows =
            parse_wipe_rows(tables.section(TAG_WIPE_ROWS).ok_or(Error::InvalidTables)?)?;
        let scene_wipes = parse_scene_wipes(
            tables
                .section(TAG_SCENE_WIPE_IDS)
                .ok_or(Error::InvalidTables)?,
        )?;
        Ok(Self {
            recipes,
            transition,
            option_lists,
            wipe_params,
            wipe_rows,
            scene_wipes,
        })
    }

    pub fn recipes(&self) -> &[Recipe] {
        &self.recipes
    }

    pub fn option_lists(&self) -> &[Vec<u16>] {
        &self.option_lists
    }

    /// Option-list index for a scene-to-scene transition. Scene ids are
    /// 1-based and a zero matrix entry means no list is defined.
    pub fn transition_list(&self, from: u8, to: u8) -> Option<usize> {
        if !(1..=SCENE_COUNT as u8).contains(&from) || !(1..=SCENE_COUNT as u8).contains(&to) {
            return None;
        }
        let index = (from as usize - 1) * SCENE_COUNT + (to as usize - 1);
        let list = self.transition[index];
        if list == 0 || list as usize > self.option_lists.len() {
            None
        } else {
            Some(list as usize - 1)
        }
    }

    pub fn wipe_param(&self, id: u16) -> WipeParam {
        self.wipe_params
            .get(id as usize)
            .copied()
            .unwrap_or_default()
    }

    pub fn wipe_rows(&self, id: u16) -> Option<&[WipeEntry]> {
        self.wipe_rows.get(id as usize).map(Vec::as_slice)
    }

    /// Wipe id pair for a scene: entry 0 applies while a wipe stays on the
    /// base scene, entry 1 once it has moved away.
    pub fn scene_wipe_ids(&self, scene: u8) -> Option<[u8; 2]> {
        if !(1..=SCENE_COUNT as u8).contains(&scene) {
            return None;
        }
        self.scene_wipes.get(scene as usize - 1).copied()
    }
}

// A zero record id ends the pool; trailing rows are ignored.
fn parse_recipes(section: &[u8]) -> Result<Vec<Recipe>, Error> {
    if section.len() % 17 != 0 {
        return Err(Error::InvalidTables);
    }
    let mut recipes = Vec::new();
    for row in section.chunks_exact(17) {
        let recipe = Recipe::parse(row).ok_or(Error::InvalidTables)?;
        if recipe.id == 0 {
            break;
        }
        recipes.push(recipe);
    }
    Ok(recipes)
}

fn parse_option_lists(section: &[u8]) -> Result<Vec<Vec<u16>>, Error> {
    let count = read_u16(section, 0).ok_or(Error::InvalidTables)? as usize;
    let mut lists = Vec::with_capacity(count);
    let mut cursor = 2;
    for _ in 0..count {
        let words = read_u16(section, cursor).ok_or(Error::InvalidTables)? as usize;
        cursor += 2;
        let end = cursor
            .checked_add(words.checked_mul(2).ok_or(Error::InvalidTables)?)
            .ok_or(Error::InvalidTables)?;
        if end > section.len() {
            return Err(Error::InvalidTables);
        }
        let mut list = Vec::with_capacity(words);
        for index in 0..words {
            list.push(read_u16(section, cursor + index * 2).ok_or(Error::InvalidTables)?);
        }
        lists.push(list);
        cursor = end;
    }
    if cursor != section.len() {
        return Err(Error::InvalidTables);
    }
    Ok(lists)
}

fn parse_wipe_params(section: &[u8]) -> Result<Vec<WipeParam>, Error> {
    if section.len() != WIPE_ID_COUNT * 3 {
        return Err(Error::InvalidTables);
    }
    let mut params = Vec::with_capacity(WIPE_ID_COUNT);
    for triple in section.chunks_exact(3) {
        params.push(WipeParam {
            target_band: triple[0],
            post_band: triple[1],
            next_scene: triple[2],
        });
    }
    Ok(params)
}

fn parse_wipe_rows(section: &[u8]) -> Result<Vec<Vec<WipeEntry>>, Error> {
    let mut rows = Vec::with_capacity(WIPE_ID_COUNT);
    let mut cursor = 0;
    for _ in 0..WIPE_ID_COUNT {
        let count = read_u16(section, cursor).ok_or(Error::InvalidTables)? as usize;
        cursor += 2;
        let end = cursor
            .checked_add(count.checked_mul(6).ok_or(Error::InvalidTables)?)
            .ok_or(Error::InvalidTables)?;
        if end > section.len() {
            return Err(Error::InvalidTables);
        }
        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            let offset = cursor + index * 6;
            let word = read_u16(section, offset).ok_or(Error::InvalidTables)?;
            let dx = read_u16(section, offset + 2).ok_or(Error::InvalidTables)? as i16;
            let dy = read_u16(section, offset + 4).ok_or(Error::InvalidTables)? as i16;
            entries.push(WipeEntry {
                obj_index: word & 0x7fff,
                mirror: word & 0x8000 != 0,
                dx,
                dy,
            });
        }
        rows.push(entries);
        cursor = end;
    }
    if cursor != section.len() {
        return Err(Error::InvalidTables);
    }
    Ok(rows)
}

fn parse_scene_wipes(section: &[u8]) -> Result<[[u8; 2]; SCENE_COUNT], Error> {
    if section.len() != SCENE_COUNT * 2 {
        return Err(Error::InvalidTables);
    }
    let mut scene_wipes = [[0u8; 2]; SCENE_COUNT];
    for (index, pair) in scene_wipes.iter_mut().enumerate() {
        *pair = [section[index * 2], section[index * 2 + 1]];
    }
    Ok(scene_wipes)
}

/// Maps an HHMM-style time bucket into one of 16 schedule slots.
pub fn hour_hash(value: u32) -> u8 {
    (((value / 50) + ((value % 100) / 30) + 14) % 16) as u8
}

/// Slot the schedule runs in at `now`, offset from the configured start
/// time so the selection rotates through the day in half-hour steps.
pub fn time_seed(now: Hm, start_time: u16) -> u8 {
    let bucket = now.hour as u32 * 100 + if now.minute >= 30 { 30 } else { 0 };
    let start = start_time as u32;
    (hour_hash(bucket) + 16 - hour_hash(start)) % 16
}

/// Special-calendar code for the date: late October, Christmas week, the
/// New Year window, and mid-March each get a code; 0 is an ordinary day.
pub fn holiday_code(month: u8, day: u8) -> u8 {
    if month == 10 && day > 28 {
        1
    } else if month == 12 && (23..=25).contains(&day) {
        2
    } else if month == 12 && day > 28 {
        3
    } else if month == 1 && day == 1 {
        3
    } else if month == 3 && (15..=17).contains(&day) {
        4
    } else {
        0
    }
}

/// Outcome of a rebuild: the slot and holiday inputs, leftover budget,
/// special-record bookkeeping, and the first record's gate.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfo {
    pub slot: u8,
    pub holiday: u8,
    pub budget_left: i32,
    pub special: Option<usize>,
    pub special_flag: bool,
    pub first_scene: u8,
    pub first_band: i8,
}

/// Playlist builder and scene transition animator over the recipe pool.
/// Owns the selection RNG so builds replay deterministically.
#[derive(Clone, Debug)]
pub struct Scheduler {
    tables: ScheduleTables,
    pool: Vec<Recipe>,
    rng: Rng,
    mask: u16,
    current: Option<usize>,
    previous: Option<usize>,
    special: Option<usize>,
    special_flag: bool,
    playlist: Vec<usize>,
    folded: Vec<(u16, u16)>,
    cursor: usize,
    /// Requested destination scene; `scene` holds the live scene while a
    /// wipe is in flight.
    base_scene: u8,
    scene: u8,
    band: u8,
    /// Band to adopt once the wipe reaches its target band.
    pending_band: Option<i8>,
    wipe_target_band: u8,
    wipe_post_band: u8,
    wipe_next_scene: u8,
    wipe_cursor: Option<usize>,
    picked_wipe: Option<u16>,
    cached_list: Option<usize>,
    sprite: Option<WipeEntry>,
}

impl Scheduler {
    pub fn new(tables: &Tables) -> Result<Self, Error> {
        let tables = ScheduleTables::from_tables(tables)?;
        let pool = tables.recipes.clone();
        Ok(Self {
            tables,
            pool,
            rng: Rng::new(),
            mask: MASK_ALL,
            current: None,
            previous: None,
            special: None,
            special_flag: false,
            playlist: Vec::new(),
            folded: Vec::new(),
            cursor: 0,
            base_scene: 1,
            scene: 1,
            band: 0,
            pending_band: None,
            wipe_target_band: 0,
            wipe_post_band: 0,
            wipe_next_scene: 0,
            wipe_cursor: None,
            picked_wipe: None,
            cached_list: None,
            sprite: None,
        })
    }

    pub fn tables(&self) -> &ScheduleTables {
        &self.tables
    }

    pub fn rng(&self) -> &Rng {
        &self.rng
    }

    pub fn rng_mut(&mut self) -> &mut Rng {
        &mut self.rng
    }

    pub fn pool(&self) -> &[Recipe] {
        &self.pool
    }

    pub fn recipe(&self, index: usize) -> Option<&Recipe> {
        self.pool.get(index)
    }

    pub fn mask(&self) -> u16 {
        self.mask
    }

    pub fn playlist(&self) -> &[usize] {
        &self.playlist
    }

    /// The record flag/state folds accepted during the last build, in
    /// fold order; the builder applies them to the session mask and the
    /// scene-mode owner replays the same order before the layout.
    pub fn folded_flags(&self) -> &[(u16, u16)] {
        &self.folded
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn current_record(&self) -> Option<usize> {
        self.playlist.get(self.cursor).copied()
    }

    pub fn advance_cursor(&mut self) -> bool {
        self.cursor = self.cursor.saturating_add(1);
        self.cursor < self.playlist.len()
    }

    /// Commits a completed record's follow-up scene and band directly. The
    /// band clamps to the 0..7 range the animator operates on; shipped
    /// commit values are already in range.
    pub fn commit(&mut self, scene: u8, band: i8) {
        self.scene = scene;
        self.band = band.clamp(0, BAND_COUNT as i8 - 1) as u8;
    }

    /// Flips the record's not-running (armed) bit: `running` clears it when
    /// the record activates, and setting it again marks completion.
    pub fn set_running(&mut self, index: usize, running: bool) {
        if let Some(record) = self.pool.get_mut(index) {
            if running {
                record.state &= !ARMED;
            } else {
                record.state |= ARMED;
            }
        }
    }

    pub fn special_record(&self) -> Option<usize> {
        self.special
    }

    pub fn consume_special(&mut self, index: usize) -> bool {
        if self.special == Some(index) {
            self.special = None;
            true
        } else {
            false
        }
    }

    pub fn base_scene(&self) -> u8 {
        self.base_scene
    }

    pub fn scene(&self) -> u8 {
        self.scene
    }

    pub fn band(&self) -> u8 {
        self.band
    }

    pub fn pending_band(&self) -> Option<i8> {
        self.pending_band
    }

    pub fn wipe_target_band(&self) -> u8 {
        self.wipe_target_band
    }

    pub fn wipe_post_band(&self) -> u8 {
        self.wipe_post_band
    }

    pub fn wipe_next_scene(&self) -> u8 {
        self.wipe_next_scene
    }

    pub fn active_sprite(&self) -> Option<WipeEntry> {
        self.sprite
    }

    /// Day-rollover bookkeeping: advances the story-day counter when the
    /// date changed, wraps it after the 11-day cycle, and lets a completed
    /// special record push the introduction marker forward. Clears the
    /// special flag either way.
    pub fn reconcile(&mut self, settings: &mut Settings, date: Date, completed: bool) {
        let changed = settings.current_year != date.year
            || settings.current_month != date.month as u16
            || settings.current_day != date.day as u16;
        if changed {
            if settings.num_days < settings.introduction {
                settings.num_days = settings.num_days.wrapping_add(1);
            }
            if settings.num_days > 11 || settings.num_days < 2 {
                settings.num_days = 1;
                settings.introduction = 1;
            }
            settings.current_year = date.year;
            settings.current_month = date.month as u16;
            settings.current_day = date.day as u16;
        }
        if completed && self.special_flag && settings.introduction <= settings.num_days {
            settings.introduction = settings.introduction.wrapping_add(1);
        }
        self.special_flag = false;
    }

    /// Mode-compatibility check between a record's declared state bits and
    /// the session mask folded so far. The bit groups and their exclusions
    /// follow the spec's selection rules.
    fn compat(mask: u16, state: u16) -> bool {
        if mask == MASK_ALL {
            return true;
        }
        if state & 0x20 != 0 && mask & 0x2a != 0 {
            return false;
        }
        if state & 0x10 != 0 && mask & 0x15 != 0 {
            return false;
        }
        if state & 1 != 0 {
            if state & 2 == 0 && mask & 0x2a != 0 {
                return false;
            }
            if state & 4 == 0 && mask & 0x30 != 0 {
                return false;
            }
        }
        if state & 2 != 0 {
            if state & 1 == 0 && mask & 0x15 != 0 {
                return false;
            }
            if state & 8 == 0 && mask & 0x30 != 0 {
                return false;
            }
        }
        if state & 4 != 0 {
            if state & 8 == 0 && mask & 0x2a != 0 {
                return false;
            }
            if state & 1 == 0 && mask & 0x0c != 0 {
                return false;
            }
        }
        if state & 8 != 0 {
            if state & 4 == 0 && mask & 0x15 != 0 {
                return false;
            }
            if state & 2 == 0 && mask & 0x0c != 0 {
                return false;
            }
        }
        true
    }

    /// Accumulates a record's mode bits into the session mask. An all-ones
    /// state+flags pair resets the mask to unrestricted; otherwise the first
    /// constrained record starts accumulation from zero.
    fn fold_mask(&mut self, flags: u16, state: u16) {
        self.folded.push((flags, state));
        if state == MASK_ALL && flags == MASK_ALL {
            self.mask = MASK_ALL;
            return;
        }
        if self.mask == MASK_ALL && state & 0x3f != 0 {
            self.mask = 0;
        }
        if state & 0x20 != 0 {
            self.mask = 1;
        } else if state & 0x10 != 0 {
            self.mask = 2;
        }
        if state & 1 != 0 {
            self.mask |= 4;
        }
        if state & 2 != 0 {
            self.mask |= 8;
        }
        if state & 4 != 0 {
            self.mask |= 0x10;
        }
        if state & 8 != 0 {
            self.mask |= 0x20;
        }
    }

    /// Rolls one RNG draw against cumulative weights scaled by 655 (one
    /// weight unit is about one percent); returns the 1-based index hit, or
    /// 0 if a weight is zero or the roll falls past the end.
    fn dice(&mut self, weights: &[u8]) -> u8 {
        let mut roll = self.rng.next_u16() as u32;
        for (index, &weight) in weights.iter().enumerate() {
            if weight == 0 {
                return 0;
            }
            let threshold = 655u32 * weight as u32;
            if roll < threshold {
                return index as u8 + 1;
            }
            roll -= threshold;
        }
        0
    }

    /// Selects one record of the given kind: scans the pool for eligibility
    /// (kind flag, non-zero sub-id, slot range, budget headroom, mode
    /// compatibility) and picks among the eligible set by weight. Special
    /// records are gated by a 1-in-10 roll and match the story marker.
    fn d50(
        &mut self,
        kind: u8,
        slot: u8,
        budget: i32,
        story_day: u8,
        marker: &mut u8,
    ) -> Option<usize> {
        let mut budget = budget;
        if kind == PRIMARY_KIND {
            budget = 999;
        } else if kind == SPECIAL_KIND {
            if self.rng.next_u16() % 10 != 0 {
                return None;
            }
            *marker = story_day;
            budget = 999;
        }
        let slot_value = slot as i16;
        let mask = self.mask;
        let mut total: u16 = 0;
        let mut index = 0;
        while let Some(record) = self.pool.get_mut(index) {
            if record.id == 0 {
                break;
            }
            record.state &= !ELIGIBLE;
            let accept = if kind == SPECIAL_KIND && record.special == *marker as i8 {
                true
            } else {
                record.flags & kind as u16 != 0
                    && record.sub_id != 0
                    && record.slot_lo as i16 <= slot_value
                    && slot_value < record.slot_hi as i16
                    && record.special == 0
                    && record.cost as i32 / 2 < budget
                    && Self::compat(mask, record.state)
            };
            if accept {
                record.state |= ELIGIBLE;
                total = total.wrapping_add(record.weight as u16);
            }
            index += 1;
        }
        if total == 0 {
            return None;
        }
        let mut remaining = (self.rng.next_u16() % total) as i32 + 1;
        for index in 0..self.pool.len() {
            let record = &self.pool[index];
            if record.id == 0 {
                break;
            }
            if record.state & ELIGIBLE == 0 {
                continue;
            }
            remaining -= record.weight as i32;
            if remaining <= 0 {
                return Some(index);
            }
        }
        None
    }

    /// Builds one playlist: optionally a special record, then the primary
    /// record, then an optional "aside" plus filler records until the budget
    /// is spent or the playlist is full. Repeatable records may be placed
    /// several times via a count roll. The primary closes the playlist and
    /// every selected record is armed; returns the leftover budget.
    pub fn build(&mut self, slot: u8, budget: i32, settings: &mut Settings) -> Result<i32, Error> {
        self.playlist.clear();
        self.folded.clear();
        let story_day = settings.num_days;
        let mut marker = settings.introduction;
        let special = self.d50(SPECIAL_KIND, slot, 0, story_day, &mut marker);
        let mut aside: Option<usize> = None;
        let mut primary: Option<usize> = None;
        if let Some(index) = special {
            if Some(index) != self.current && Some(index) != self.previous {
                self.special = Some(index);
                if self.pool[index].flags & 4 != 0 {
                    primary = Some(index);
                } else {
                    aside = Some(index);
                }
            }
        }
        while match primary {
            None => true,
            Some(index) => {
                Some(index) == self.current || (aside.is_some() && self.pool[index].flags & 1 != 0)
            }
        } {
            primary = self.d50(PRIMARY_KIND, slot, 0, story_day, &mut marker);
            if primary.is_none() {
                return Err(Error::SelectionEmpty);
            }
        }
        let primary = primary.ok_or(Error::SelectionEmpty)?;
        let mut budget = budget - self.pool[primary].cost as i32;
        self.fold_mask(self.pool[primary].flags, self.pool[primary].state);
        self.current = Some(primary);
        if let Some(index) = aside {
            budget -= self.pool[index].cost as i32;
            self.fold_mask(self.pool[index].flags, self.pool[index].state);
        }
        self.previous = aside;
        if self.pool[primary].special == marker as i8
            || aside.map_or(false, |index| self.pool[index].special == marker as i8)
        {
            self.special_flag = true;
        }
        let mut has_aside = aside.is_some();
        if self.pool[primary].flags & 1 != 0 {
            budget = 0;
        } else {
            let mut placed = false;
            if has_aside {
                let index = aside.ok_or(Error::SelectionEmpty)?;
                if self.pool[index].flags & 1 != 0 && self.dice(&[0x32]) != 0 {
                    self.playlist.push(index);
                    has_aside = false;
                    placed = true;
                }
            }
            if !placed {
                let first = self
                    .d50(FIRST_KIND, slot, budget, story_day, &mut marker)
                    .ok_or(Error::SelectionEmpty)?;
                self.playlist.push(first);
                budget -= self.pool[first].cost as i32;
                self.fold_mask(self.pool[first].flags, self.pool[first].state);
            }
        }
        while budget != 0 && self.playlist.len() < PLAYLIST_MAX {
            if has_aside {
                let index = aside.ok_or(Error::SelectionEmpty)?;
                if self.dice(&[5]) != 0 {
                    self.playlist.push(index);
                    has_aside = false;
                    continue;
                }
            }
            let Some(record_index) = self.d50(FILLER_KIND, slot, budget, story_day, &mut marker)
            else {
                break;
            };
            let mut count = 1i32;
            if self.pool[record_index].flags & 8 != 0 {
                loop {
                    count = self.dice(&[10, 20, 30, 20, 10, 10]) as i32;
                    if count == 0 {
                        continue;
                    }
                    let total_cost = self.pool[record_index].cost as i32 * count;
                    if !(count > 1 && total_cost != budget && budget <= total_cost) {
                        break;
                    }
                }
            }
            for _ in 0..count {
                if self.playlist.len() >= PLAYLIST_MAX {
                    break;
                }
                self.playlist.push(record_index);
                budget -= self.pool[record_index].cost as i32;
                self.fold_mask(self.pool[record_index].flags, self.pool[record_index].state);
            }
        }
        self.playlist.push(primary);
        for index in 0..self.playlist.len() {
            let record = self.playlist[index];
            self.pool[record].state |= ARMED;
        }
        settings.introduction = marker;
        Ok(budget)
    }

    /// Reconciles day bookkeeping, rebuilds the playlist for the current
    /// half-hour slot and date, and seeds scene/band from the first
    /// record's gate.
    pub fn rebuild(
        &mut self,
        settings: &mut Settings,
        now: Hm,
        date: Date,
        completed: bool,
    ) -> Result<BuildInfo, Error> {
        let slot = time_seed(now, settings.start_time);
        let holiday = holiday_code(date.month, date.day);
        self.mask = MASK_ALL;
        self.reconcile(settings, date, completed);
        let budget_left = self.build(slot, BUILDER_BUDGET, settings)?;
        self.cursor = 0;
        let first = *self.playlist.first().ok_or(Error::SelectionEmpty)?;
        let first_scene = self.pool[first].gate_scene;
        let first_band = self.pool[first].gate_band;
        self.scene = first_scene;
        self.band = first_band as u8;
        Ok(BuildInfo {
            slot,
            holiday,
            budget_left,
            special: self.special,
            special_flag: self.special_flag,
            first_scene,
            first_band,
        })
    }

    /// Clears wipe animation state and re-aims the target band at the
    /// current band.
    pub fn reset_wipe(&mut self) {
        self.wipe_cursor = None;
        self.picked_wipe = None;
        self.cached_list = None;
        self.wipe_target_band = self.band;
    }

    /// Requests a destination scene (0 keeps the current one) and band (-1
    /// keeps the current one). Returns whether the committed scene and band
    /// already satisfy the request.
    pub fn request(&mut self, scene: u8, band: i8) -> bool {
        if scene != 0 {
            self.base_scene = scene;
        }
        if band != -1 {
            self.pending_band = Some(band);
        }
        (scene == 0 || self.scene == scene) && (band == -1 || self.band as i8 == band)
    }

    fn row_entry(&self, wipe_id: u16, band: u8) -> Option<WipeEntry> {
        self.tables
            .wipe_rows(wipe_id)
            .and_then(|rows| rows.get(band as usize))
            .copied()
    }

    /// Weighted wipe pick inside one option list: finds the section keyed by
    /// the source scene (stored as `0 - scene`), then rolls over its
    /// (wipe, weight) pairs until the roll is covered.
    fn pick_wipe(&mut self, list_index: usize, from_scene: u8) -> Option<u16> {
        let words = self.tables.option_lists.get(list_index)?;
        let key = 0u16.wrapping_sub(from_scene as u16);
        let mut position = 0;
        while let Some(&word) = words.get(position) {
            if word == OPTION_KEY_END || word == key {
                break;
            }
            position += 1;
        }
        if *words.get(position)? != key {
            return None;
        }
        let mut cursor = position + 1;
        let mut remaining = (self.rng.next_u16() % 100) as i32;
        loop {
            let wipe = *words.get(cursor)?;
            let weight = *words.get(cursor + 1)? as i32;
            let difference = remaining - weight;
            if difference != 0 && weight <= remaining {
                remaining = difference;
                cursor += 2;
            } else {
                return u8::try_from(wipe).ok().map(u16::from);
            }
        }
    }

    /// Runs the gated advancement half of the transition animator: wipe
    /// pick, pending-band adoption, band stepping and the picked-table
    /// cursor walk. Returns whether the animator returned early without
    /// touching the selected sprite or reloading the gate.
    fn advance_wipe(&mut self) -> bool {
        if self.cached_list.is_none() && self.scene != self.base_scene {
            self.cached_list = self.tables.transition_list(self.scene, self.base_scene);
        }
        if let Some(list_index) = self.cached_list {
            if self.wipe_cursor.is_none() {
                let Some(picked) = self.pick_wipe(list_index, self.scene) else {
                    return true;
                };
                let params = self.tables.wipe_param(picked);
                self.wipe_target_band = params.target_band;
                self.wipe_post_band = params.post_band;
                self.wipe_next_scene = params.next_scene;
                if self
                    .tables
                    .wipe_rows(picked)
                    .map_or(false, |rows| !rows.is_empty())
                {
                    self.picked_wipe = Some(picked);
                    self.wipe_cursor = Some(0);
                } else {
                    self.picked_wipe = None;
                    self.wipe_cursor = None;
                    self.band = self.wipe_post_band;
                    self.scene = self.wipe_next_scene;
                    if self.wipe_next_scene == self.base_scene {
                        self.cached_list = None;
                    }
                }
            }
        }
        if let Some(request) = self.pending_band {
            if self.scene == self.base_scene && self.band == self.wipe_target_band {
                if self.wipe_target_band as i8 == request {
                    if let Some(ids) = self.tables.scene_wipe_ids(self.scene) {
                        self.sprite = self.row_entry(ids[0] as u16, self.band);
                    }
                    self.pending_band = None;
                } else {
                    self.wipe_target_band = request as u8;
                }
            }
        }
        if self.band != self.wipe_target_band {
            let delta = self.band as i32 - self.wipe_target_band as i32;
            let step = if delta == 4 || delta == -4 {
                if self.rng.next_u16() & 1 == 0 {
                    1
                } else {
                    -1
                }
            } else if delta < -4 || (delta > 0 && delta < 4) {
                -1
            } else {
                1
            };
            self.band = ((self.band as i32 + step) & 7) as u8;
            if let Some(ids) = self.tables.scene_wipe_ids(self.scene) {
                let wipe_id = if self.scene == self.base_scene {
                    ids[0]
                } else {
                    ids[1]
                };
                self.sprite = self.row_entry(wipe_id as u16, self.band);
            }
        }
        if let Some(cursor) = self.wipe_cursor {
            if self.band == self.wipe_target_band {
                let Some(picked) = self.picked_wipe else {
                    return false;
                };
                let Some(rows) = self.tables.wipe_rows(picked) else {
                    return false;
                };
                if let Some(&entry) = rows.get(cursor) {
                    self.sprite = Some(entry);
                    if cursor + 1 >= rows.len() {
                        self.band = self.wipe_post_band;
                        self.scene = self.wipe_next_scene;
                        self.wipe_cursor = None;
                        self.picked_wipe = None;
                        if self.wipe_next_scene == self.base_scene {
                            self.cached_list = None;
                        }
                    } else {
                        self.wipe_cursor = Some(cursor + 1);
                    }
                }
            }
        }
        false
    }

    /// Steps the wipe animator once. The gate paces advancement and
    /// redraws: the selected sprite entry persists across calls and
    /// completion, so it is returned on every call until another entry
    /// replaces it.
    pub fn tick_wipe(&mut self, master: &mut Master) -> Option<WipeEntry> {
        if master.wipe_gate == 0 {
            let aborted = self.advance_wipe();
            if !aborted && self.sprite.is_some() {
                master.request_wipe();
            }
        }
        self.sprite
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{Master, WIPE_GATE_RELOAD};

    fn shipped_scheduler() -> Scheduler {
        Scheduler::new(&Tables::shipped_default()).unwrap()
    }

    fn shipped_settings() -> Settings {
        let mut settings = Settings::default();
        settings.start_time = 900;
        settings.num_days = 1;
        settings.introduction = 1;
        settings.current_year = 2021;
        settings.current_month = 5;
        settings.current_day = 10;
        settings
    }

    #[test]
    fn default_tables_expose_scheduling_data() {
        let tables = ScheduleTables::from_tables(&Tables::shipped_default()).unwrap();
        assert_eq!(tables.recipes().len(), 80);
        assert_eq!(tables.recipes()[0].id, 0x00c8);
        assert_eq!(tables.recipes()[0].sub_id, 0);
        assert_eq!(tables.recipes()[79].id, 0x00d7);
        assert_eq!(tables.option_lists().len(), 30);
        assert!(tables.transition_list(1, 2).is_some());
        assert_eq!(tables.transition_list(1, 1), None);
        assert_eq!(
            tables.wipe_param(1),
            WipeParam {
                target_band: 5,
                post_band: 5,
                next_scene: 5
            }
        );
        assert_eq!(tables.wipe_rows(1).unwrap().len(), 16);
        assert_eq!(
            tables.wipe_rows(1).unwrap()[0],
            WipeEntry {
                obj_index: 0x13,
                mirror: true,
                dx: 306,
                dy: 238
            }
        );
        assert_eq!(
            tables.wipe_rows(5).unwrap()[7],
            WipeEntry {
                obj_index: 9,
                mirror: false,
                dx: 300,
                dy: 244
            }
        );
        assert_eq!(tables.scene_wipe_ids(1), Some([6, 5]));
        assert_eq!(tables.scene_wipe_ids(6), Some([34, 33]));
    }

    #[test]
    fn time_seed_half_hour_buckets_rotate_the_schedule() {
        assert_eq!(hour_hash(1430), 11);
        assert_eq!(hour_hash(900), 0);
        assert_eq!(time_seed(Hm::new(14, 45), 900), 11);
        assert_eq!(time_seed(Hm::new(14, 29), 900), 10);
        assert_eq!(time_seed(Hm::new(0, 0), 0), 0);
        assert_eq!(time_seed(Hm::new(23, 30), 2330), 0);
    }

    #[test]
    fn holiday_detector_matches_the_calendar_rules() {
        assert_eq!(holiday_code(10, 28), 0);
        assert_eq!(holiday_code(10, 29), 1);
        assert_eq!(holiday_code(12, 22), 0);
        assert_eq!(holiday_code(12, 23), 2);
        assert_eq!(holiday_code(12, 25), 2);
        assert_eq!(holiday_code(12, 26), 0);
        assert_eq!(holiday_code(12, 29), 3);
        assert_eq!(holiday_code(1, 1), 3);
        assert_eq!(holiday_code(1, 2), 0);
        assert_eq!(holiday_code(3, 14), 0);
        assert_eq!(holiday_code(3, 15), 4);
        assert_eq!(holiday_code(3, 17), 4);
        assert_eq!(holiday_code(3, 18), 0);
    }

    #[test]
    fn reconciliation_tracks_day_rollover_and_special_markers() {
        let mut scheduler = shipped_scheduler();
        let mut settings = Settings {
            num_days: 2,
            introduction: 3,
            current_year: 2026,
            current_month: 12,
            current_day: 20,
            ..Settings::default()
        };
        scheduler.reconcile(&mut settings, Date::new(2026, 12, 20), false);
        assert_eq!(settings.num_days, 2);
        assert_eq!(settings.introduction, 3);
        assert_eq!(settings.current_day, 20);

        scheduler.reconcile(&mut settings, Date::new(2026, 12, 21), false);
        assert_eq!(settings.num_days, 3);
        assert_eq!(settings.introduction, 3);
        assert_eq!(settings.current_day, 21);

        scheduler.special_flag = true;
        scheduler.reconcile(&mut settings, Date::new(2026, 12, 21), true);
        assert_eq!(settings.introduction, 4);
        assert!(!scheduler.special_flag);

        scheduler.special_flag = true;
        scheduler.reconcile(&mut settings, Date::new(2026, 12, 21), false);
        assert_eq!(settings.introduction, 4);
        assert!(!scheduler.special_flag);

        let mut overflow = Settings {
            num_days: 11,
            introduction: 12,
            current_year: 2026,
            current_month: 12,
            current_day: 20,
            ..Settings::default()
        };
        scheduler.reconcile(&mut overflow, Date::new(2026, 12, 21), false);
        assert_eq!((overflow.num_days, overflow.introduction), (1, 1));
    }

    #[test]
    fn playlist_trace_matches_the_reference_simulation() {
        let mut scheduler = shipped_scheduler();
        let mut settings = shipped_settings();
        let info = scheduler
            .rebuild(
                &mut settings,
                Hm::new(14, 45),
                Date::new(2026, 12, 20),
                true,
            )
            .unwrap();
        assert_eq!(info.slot, 11);
        assert_eq!(info.holiday, 0);
        assert_eq!(info.budget_left, 0);
        assert!(!info.special_flag);
        assert_eq!(info.special, None);
        assert_eq!(settings.num_days, 1);
        assert_eq!(settings.introduction, 1);
        assert_eq!(settings.current_year, 2026);
        let expected = [
            30usize, 3, 17, 77, 54, 54, 54, 54, 54, 74, 28, 51, 5, 6, 34, 65, 24,
        ];
        assert_eq!(scheduler.playlist(), &expected);
        assert_eq!(info.first_scene, 4);
        assert_eq!(info.first_band, 2);
        assert_eq!(scheduler.scene(), 4);
        assert_eq!(scheduler.band(), 2);
        for &index in scheduler.playlist() {
            assert!(scheduler.pool()[index].is_armed());
        }
        let mut expected_rng = Rng::new();
        for _ in 0..25 {
            expected_rng.next_u16();
        }
        assert_eq!(scheduler.rng(), &expected_rng);
    }

    #[test]
    fn second_playlist_trace_uses_another_slot_and_holiday() {
        let mut scheduler = shipped_scheduler();
        let mut settings = shipped_settings();
        let info = scheduler
            .rebuild(&mut settings, Hm::new(12, 0), Date::new(2026, 3, 16), true)
            .unwrap();
        assert_eq!(info.slot, 6);
        assert_eq!(info.holiday, 4);
        assert_eq!(info.budget_left, 0);
        assert_eq!(
            scheduler.playlist(),
            &[2usize, 3, 17, 77, 54, 54, 54, 54, 54, 74, 28, 51, 5, 64, 64, 6, 77, 44, 31,]
        );
        let mut expected_rng = Rng::new();
        for _ in 0..17 {
            expected_rng.next_u16();
        }
        assert_eq!(scheduler.rng(), &expected_rng);
    }

    #[test]
    fn special_gate_updates_the_marker_and_marks_the_playlist() {
        let mut scheduler = shipped_scheduler();
        loop {
            let mut probe = scheduler.rng().clone();
            if probe.next_u16() % 10 == 0 {
                break;
            }
            scheduler.rng_mut().next_u16();
        }
        let mut settings = Settings {
            num_days: 4,
            introduction: 2,
            ..Settings::default()
        };
        scheduler.build(0, BUILDER_BUDGET, &mut settings).unwrap();
        assert_eq!(settings.introduction, 4);
        assert!(scheduler.special_record().is_some());
        let special = scheduler.special_record().unwrap();
        assert_eq!(scheduler.pool()[special].special, 4);
        assert!(scheduler.pool()[special].is_armed());
    }

    #[test]
    fn wipe_transition_steps_bands_and_walks_the_picked_table() {
        let mut scheduler = shipped_scheduler();
        let mut master = Master::default();
        assert_eq!(scheduler.tick_wipe(&mut master), None);
        assert_eq!(master.wipe_gate, 0, "no advancement means no reload");
        assert!(!scheduler.request(2, -1));
        assert_eq!(scheduler.base_scene(), 2);
        let first = scheduler.tick_wipe(&mut master).unwrap();
        assert_eq!(first.obj_index, 9);
        assert_eq!(first.mirror, false);
        assert_eq!((first.dx, first.dy), (300, 244));
        assert_eq!(scheduler.wipe_target_band(), 5);
        assert_eq!(scheduler.wipe_post_band(), 5);
        assert_eq!(scheduler.wipe_next_scene(), 5);
        assert_eq!(scheduler.band(), 7);
        assert_eq!(master.wipe_gate, WIPE_GATE_RELOAD);
        // The gate paces advancement only: the selected entry is returned
        // on every call between band steps, without advancing or
        // reloading the gate.
        assert_eq!(scheduler.tick_wipe(&mut master), Some(first));
        master.fire();
        assert_eq!(scheduler.tick_wipe(&mut master), Some(first));
        assert_eq!(scheduler.band(), 7);
        assert_eq!(master.wipe_gate, WIPE_GATE_RELOAD - 1);

        for expected in [6u8, 5] {
            for _ in 0..WIPE_GATE_RELOAD {
                master.fire();
            }
            scheduler.tick_wipe(&mut master).unwrap();
            assert_eq!(scheduler.band(), expected);
        }
        assert_eq!(scheduler.scene(), 1);
        let held = scheduler.tables().wipe_rows(1).unwrap()[0];
        assert_eq!(scheduler.tick_wipe(&mut master), Some(held));
        for index in 1..16 {
            for _ in 0..WIPE_GATE_RELOAD {
                master.fire();
            }
            let sprite = scheduler.tick_wipe(&mut master).unwrap();
            let expected = scheduler.tables().wipe_rows(1).unwrap()[index];
            assert_eq!(sprite, expected);
            if index < 15 {
                assert_eq!(scheduler.scene(), 1);
            }
        }
        // Drawing the last entry checks the zero sentinel on the same call:
        // it adopts the next scene and band but keeps the selected sprite,
        // so the sprite persists instead of blinking off.
        assert_eq!(scheduler.scene(), 5);
        assert_eq!(scheduler.band(), 5);
        assert_eq!(scheduler.base_scene(), 2);
        let last = scheduler.tables().wipe_rows(1).unwrap()[15];
        assert_eq!(scheduler.tick_wipe(&mut master), Some(last));
        assert_eq!(master.wipe_gate, WIPE_GATE_RELOAD);
    }

    #[test]
    fn request_reports_satisfaction_against_committed_scene_and_band() {
        let mut scheduler = shipped_scheduler();
        assert_eq!(scheduler.scene(), 1);
        assert_eq!(scheduler.band(), 0);
        assert!(scheduler.request(0, -1));
        assert!(scheduler.request(1, 0));
        assert!(!scheduler.request(2, 0));
        assert_eq!(scheduler.base_scene(), 2);
        assert!(!scheduler.request(2, -1));
        assert_eq!(scheduler.pending_band(), Some(0));
        scheduler.base_scene = 1;
        assert!(!scheduler.request(1, 3));
        assert_eq!(scheduler.pending_band(), Some(3));
    }
}
