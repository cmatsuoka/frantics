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

/// The two wipe ids a scene uses: while the wipe stays on the base scene and
/// once it has moved away.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneWipeIds {
    pub stable: u8,
    pub transition: u8,
}

/// Decoded scheduling sections of the content tables: recipe pool, scene
/// transition matrix, option lists, and the wipe data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleTables {
    recipes: Vec<Recipe>,
    transition: [[u16; SCENE_COUNT]; SCENE_COUNT],
    option_lists: Vec<Vec<u16>>,
    wipe_params: Vec<WipeParam>,
    wipe_rows: Vec<Vec<WipeEntry>>,
    scene_wipes: [SceneWipeIds; SCENE_COUNT],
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
        let mut transition = [[0u16; SCENE_COUNT]; SCENE_COUNT];
        for (row, cells) in transition.iter_mut().enumerate() {
            for (column, cell) in cells.iter_mut().enumerate() {
                *cell = read_u16(transition_bytes, (row * SCENE_COUNT + column) * 2)
                    .ok_or(Error::InvalidTables)?;
            }
        }
        let option_lists = parse_option_lists(
            tables
                .section(TAG_OPTION_LISTS)
                .ok_or(Error::InvalidTables)?,
        )?;
        for row in &transition {
            for &list in row {
                if list as usize > option_lists.len() {
                    return Err(Error::InvalidTables);
                }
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
        let list = self.transition[from as usize - 1][to as usize - 1];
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

    /// The wipe ids a scene uses while stable on the base scene and once the
    /// wipe has moved away.
    pub fn scene_wipe_ids(&self, scene: u8) -> Option<SceneWipeIds> {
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

fn parse_scene_wipes(section: &[u8]) -> Result<[SceneWipeIds; SCENE_COUNT], Error> {
    if section.len() != SCENE_COUNT * 2 {
        return Err(Error::InvalidTables);
    }
    let mut scene_wipes = [SceneWipeIds::default(); SCENE_COUNT];
    for (index, ids) in scene_wipes.iter_mut().enumerate() {
        *ids = SceneWipeIds {
            stable: section[index * 2],
            transition: section[index * 2 + 1],
        };
    }
    Ok(scene_wipes)
}

/// Shipped default playlist recipes: one selectable record per row. Every id
/// is nonzero; a zero id would end the pool early.
pub const DEFAULT_RECIPES: [Recipe; 80] = [
    Recipe { id: 0x00c8, weight: 0, gate_scene: 0, gate_band: 0, commit_scene: 0, commit_band: 0, cost: 0, slot_lo: 0, slot_hi: 0, special: 0, flags: 0x0000, state: 0x0000, type_id: 0x00, sub_id: 0 },
    Recipe { id: 0x00c9, weight: 30, gate_scene: 0, gate_band: 0, commit_scene: 4, commit_band: 7, cost: 15, slot_lo: 0, slot_hi: 8, special: 0, flags: 0x0201, state: 0x0000, type_id: 0x01, sub_id: 8 },
    Recipe { id: 0x00ca, weight: 10, gate_scene: 6, gate_band: 2, commit_scene: 1, commit_band: 2, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x02, sub_id: 1 },
    Recipe { id: 0x00ca, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 4, commit_band: 7, cost: 15, slot_lo: 0, slot_hi: 12, special: 0, flags: 0x0203, state: 0x0000, type_id: 0x0a, sub_id: 2 },
    Recipe { id: 0x00ca, weight: 10, gate_scene: 6, gate_band: 2, commit_scene: 0, commit_band: 0, cost: 60, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x1204, state: 0x0008, type_id: 0x02, sub_id: 2 },
    Recipe { id: 0x00cb, weight: 10, gate_scene: 4, gate_band: 0, commit_scene: 4, commit_band: 2, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x09, sub_id: 4 },
    Recipe { id: 0x00cb, weight: 10, gate_scene: 4, gate_band: 0, commit_scene: 4, commit_band: 1, cost: 10, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x09, sub_id: 6 },
    Recipe { id: 0x00cb, weight: 10, gate_scene: 4, gate_band: 0, commit_scene: 4, commit_band: 1, cost: 10, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x09, sub_id: 7 },
    Recipe { id: 0x00cb, weight: 10, gate_scene: 5, gate_band: 1, commit_scene: 0, commit_band: 0, cost: 60, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0404, state: 0x0001, type_id: 0x09, sub_id: 5 },
    Recipe { id: 0x00cc, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 45, slot_lo: 0, slot_hi: 16, special: 1, flags: 0x0204, state: 0x0008, type_id: 0x05, sub_id: 2 },
    Recipe { id: 0x00cc, weight: 10, gate_scene: 6, gate_band: 1, commit_scene: 0, commit_band: 0, cost: 60, slot_lo: 8, slot_hi: 16, special: 4, flags: 0x0205, state: 0x0008, type_id: 0x05, sub_id: 3 },
    Recipe { id: 0x00cc, weight: 10, gate_scene: 5, gate_band: 1, commit_scene: 0, commit_band: 0, cost: 30, slot_lo: 12, slot_hi: 16, special: 5, flags: 0x1804, state: 0x0008, type_id: 0x05, sub_id: 1 },
    Recipe { id: 0x00cc, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 35, slot_lo: 0, slot_hi: 16, special: 7, flags: 0x0204, state: 0x0008, type_id: 0x05, sub_id: 4 },
    Recipe { id: 0x00cc, weight: 10, gate_scene: 0, gate_band: 0, commit_scene: 0, commit_band: 0, cost: 45, slot_lo: 0, slot_hi: 16, special: 8, flags: 0x4605, state: 0x0003, type_id: 0x05, sub_id: 5 },
    Recipe { id: 0x00cd, weight: 10, gate_scene: 5, gate_band: 7, commit_scene: 5, commit_band: 7, cost: 10, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x01, sub_id: 4 },
    Recipe { id: 0x00cd, weight: 10, gate_scene: 5, gate_band: 7, commit_scene: 0, commit_band: 0, cost: 10, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0204, state: 0x0000, type_id: 0x01, sub_id: 1 },
    Recipe { id: 0x00ce, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 4, commit_band: 6, cost: 25, slot_lo: 0, slot_hi: 12, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x02, sub_id: 5 },
    Recipe { id: 0x00ce, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 4, commit_band: 6, cost: 10, slot_lo: 0, slot_hi: 12, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x02, sub_id: 7 },
    Recipe { id: 0x00ce, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 4, commit_band: 6, cost: 25, slot_lo: 12, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x02, sub_id: 9 },
    Recipe { id: 0x00ce, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 4, commit_band: 6, cost: 10, slot_lo: 12, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x02, sub_id: 8 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 4, commit_band: 6, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x03, sub_id: 1 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 4, commit_band: 6, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x03, sub_id: 2 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 5, commit_band: 2, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0403, state: 0x0000, type_id: 0x03, sub_id: 7 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 5, commit_band: 2, cost: 20, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0403, state: 0x0000, type_id: 0x03, sub_id: 8 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 0, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0004, state: 0x0010, type_id: 0x03, sub_id: 3 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 0, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0004, state: 0x0010, type_id: 0x03, sub_id: 6 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 12, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0404, state: 0x0020, type_id: 0x03, sub_id: 4 },
    Recipe { id: 0x00cf, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 10, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0204, state: 0x0005, type_id: 0x03, sub_id: 5 },
    Recipe { id: 0x00d0, weight: 15, gate_scene: 5, gate_band: 1, commit_scene: 6, commit_band: 5, cost: 30, slot_lo: 0, slot_hi: 12, special: 0, flags: 0x0203, state: 0x0000, type_id: 0x04, sub_id: 4 },
    Recipe { id: 0x00d0, weight: 15, gate_scene: 5, gate_band: 1, commit_scene: 6, commit_band: 5, cost: 30, slot_lo: 0, slot_hi: 12, special: 0, flags: 0x0203, state: 0x0000, type_id: 0x04, sub_id: 5 },
    Recipe { id: 0x00d0, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 5, commit_band: 6, cost: 60, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x0a, sub_id: 3 },
    Recipe { id: 0x00d0, weight: 10, gate_scene: 4, gate_band: 2, commit_scene: 0, commit_band: 0, cost: 20, slot_lo: 0, slot_hi: 8, special: 0, flags: 0x0204, state: 0x0000, type_id: 0x06, sub_id: 2 },
    Recipe { id: 0x00d0, weight: 10, gate_scene: 5, gate_band: 1, commit_scene: 0, commit_band: 0, cost: 50, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0004, state: 0x0000, type_id: 0x01, sub_id: 5 },
    Recipe { id: 0x00d0, weight: 10, gate_scene: 4, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0004, state: 0x0000, type_id: 0x06, sub_id: 1 },
    Recipe { id: 0x00d1, weight: 10, gate_scene: 4, gate_band: 1, commit_scene: 6, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x01, sub_id: 7 },
    Recipe { id: 0x00d1, weight: 10, gate_scene: 4, gate_band: 1, commit_scene: 0, commit_band: 0, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0204, state: 0x0000, type_id: 0x01, sub_id: 6 },
    Recipe { id: 0x00d1, weight: 10, gate_scene: 4, gate_band: 1, commit_scene: 0, commit_band: 0, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0004, state: 0x0000, type_id: 0x01, sub_id: 10 },
    Recipe { id: 0x00d1, weight: 5, gate_scene: 0, gate_band: 0, commit_scene: 0, commit_band: 0, cost: 30, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0205, state: 0x000a, type_id: 0x01, sub_id: 11 },
    Recipe { id: 0x00d1, weight: 10, gate_scene: 4, gate_band: 1, commit_scene: 0, commit_band: 0, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0004, state: 0x0000, type_id: 0x01, sub_id: 12 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 1, gate_band: 1, commit_scene: 1, commit_band: 1, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 1 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 1, gate_band: 2, commit_scene: 1, commit_band: 2, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 2 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 1, gate_band: 3, commit_scene: 1, commit_band: 3, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 3 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 2, gate_band: 1, commit_scene: 2, commit_band: 1, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 4 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 2, gate_band: 0, commit_scene: 2, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 5 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 2, gate_band: 7, commit_scene: 2, commit_band: 7, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 6 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 3, gate_band: 5, commit_scene: 3, commit_band: 5, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 7 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 3, gate_band: 6, commit_scene: 3, commit_band: 6, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 8 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 4, gate_band: 3, commit_scene: 4, commit_band: 3, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 9 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 4, gate_band: 7, commit_scene: 4, commit_band: 7, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 10 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 5, gate_band: 3, commit_scene: 5, commit_band: 3, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 11 },
    Recipe { id: 0x00d2, weight: 1, gate_scene: 6, gate_band: 0, commit_scene: 6, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 12 },
    Recipe { id: 0x00d3, weight: 10, gate_scene: 1, gate_band: 6, commit_scene: 3, commit_band: 6, cost: 60, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x02, sub_id: 3 },
    Recipe { id: 0x00d3, weight: 10, gate_scene: 1, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 105, slot_lo: 0, slot_hi: 12, special: 0, flags: 0x1204, state: 0x0008, type_id: 0x02, sub_id: 4 },
    Recipe { id: 0x00d3, weight: 10, gate_scene: 1, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 105, slot_lo: 12, slot_hi: 16, special: 0, flags: 0x1204, state: 0x0008, type_id: 0x02, sub_id: 6 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 1, gate_band: 3, commit_scene: 1, commit_band: 3, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 1, gate_band: 2, commit_scene: 1, commit_band: 2, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 1, gate_band: 1, commit_scene: 1, commit_band: 1, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 2, gate_band: 1, commit_scene: 2, commit_band: 1, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 2, gate_band: 7, commit_scene: 2, commit_band: 7, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 2, gate_band: 0, commit_scene: 2, commit_band: 0, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 3, gate_band: 5, commit_scene: 3, commit_band: 5, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 3, gate_band: 6, commit_scene: 3, commit_band: 6, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 3, gate_band: 7, commit_scene: 3, commit_band: 7, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 4, gate_band: 5, commit_scene: 4, commit_band: 5, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 5, gate_band: 3, commit_scene: 5, commit_band: 3, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 6, gate_band: 1, commit_scene: 6, commit_band: 1, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 6, gate_band: 0, commit_scene: 6, commit_band: 0, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d4, weight: 1, gate_scene: 6, gate_band: 7, commit_scene: 6, commit_band: 7, cost: 5, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x000b, state: 0x0000, type_id: 0xff, sub_id: 1 },
    Recipe { id: 0x00d5, weight: 10, gate_scene: 5, gate_band: 1, commit_scene: 6, commit_band: 5, cost: 30, slot_lo: 0, slot_hi: 16, special: 2, flags: 0x0003, state: 0x0000, type_id: 0x04, sub_id: 2 },
    Recipe { id: 0x00d5, weight: 10, gate_scene: 0, gate_band: 0, commit_scene: 0, commit_band: 0, cost: 35, slot_lo: 0, slot_hi: 16, special: 3, flags: 0x2005, state: 0x0000, type_id: 0x08, sub_id: 1 },
    Recipe { id: 0x00d5, weight: 10, gate_scene: 5, gate_band: 1, commit_scene: 6, commit_band: 5, cost: 15, slot_lo: 0, slot_hi: 16, special: 6, flags: 0x0003, state: 0x0000, type_id: 0x04, sub_id: 3 },
    Recipe { id: 0x00d5, weight: 10, gate_scene: 0, gate_band: 0, commit_scene: 0, commit_band: 0, cost: 25, slot_lo: 12, slot_hi: 16, special: 9, flags: 0x2005, state: 0x0000, type_id: 0x08, sub_id: 2 },
    Recipe { id: 0x00d5, weight: 10, gate_scene: 0, gate_band: 0, commit_scene: 0, commit_band: 0, cost: 15, slot_lo: 12, slot_hi: 16, special: 10, flags: 0x2005, state: 0x0000, type_id: 0x04, sub_id: 6 },
    Recipe { id: 0x00d5, weight: 10, gate_scene: 0, gate_band: 0, commit_scene: 0, commit_band: 0, cost: 20, slot_lo: 12, slot_hi: 16, special: 11, flags: 0x2005, state: 0x0000, type_id: 0x04, sub_id: 1 },
    Recipe { id: 0x00d6, weight: 10, gate_scene: 1, gate_band: 0, commit_scene: 1, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 15 },
    Recipe { id: 0x00d6, weight: 10, gate_scene: 3, gate_band: 0, commit_scene: 3, commit_band: 0, cost: 15, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0000, type_id: 0x07, sub_id: 16 },
    Recipe { id: 0x00d7, weight: 10, gate_scene: 5, gate_band: 6, commit_scene: 0, commit_band: 0, cost: 20, slot_lo: 0, slot_hi: 12, special: 0, flags: 0x0004, state: 0x0010, type_id: 0x01, sub_id: 9 },
    Recipe { id: 0x00d7, weight: 15, gate_scene: 1, gate_band: 0, commit_scene: 1, commit_band: 0, cost: 25, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0003, state: 0x0010, type_id: 0x09, sub_id: 1 },
    Recipe { id: 0x00d7, weight: 10, gate_scene: 1, gate_band: 5, commit_scene: 0, commit_band: 0, cost: 60, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x0004, state: 0x0010, type_id: 0x0a, sub_id: 1 },
    Recipe { id: 0x00d7, weight: 10, gate_scene: 2, gate_band: 5, commit_scene: 0, commit_band: 0, cost: 105, slot_lo: 0, slot_hi: 16, special: 0, flags: 0x1214, state: 0x0010, type_id: 0x09, sub_id: 3 },
];

/// Shipped default scene transition matrix, indexed `[from][to]` with
/// 1-based scenes shifted by one. A cell holds the option-list index to pick
/// from; 0 means no list is defined.
pub const DEFAULT_TRANSITION: [[u16; SCENE_COUNT]; SCENE_COUNT] = [
    [0, 1, 2, 3, 4, 5],
    [6, 0, 7, 8, 9, 10],
    [11, 12, 0, 13, 14, 15],
    [16, 17, 18, 0, 19, 20],
    [21, 22, 23, 24, 0, 25],
    [26, 27, 28, 29, 30, 0],
];

/// Shipped default wipe option lists: sections keyed by `0 - scene`
/// (0xffff..0xfffa for scenes 1..=6), each followed by alternating
/// (wipe id, weight) pairs, with 0xfff9 ending the list.
pub const DEFAULT_OPTION_LISTS: [&[u16]; 30] = [
    &[
        0xffff, 0x0001, 0x000d, 0x0001, 0x000c, 0x0002, 0x0019, 0x0004, 0x0019, 0x0004,
        0x0019, 0xfffe, 0x0000, 0x0000, 0xfffd, 0x000c, 0x0032, 0x000c, 0x0032, 0xfffc,
        0x0012, 0x0064, 0xfffb, 0x0019, 0x0019, 0x0019, 0x0019, 0x001a, 0x0032, 0xfffa,
        0x001e, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0010, 0x0004, 0x0011, 0x0003, 0x0019, 0x0001, 0x000d, 0x0001,
        0x000c, 0x0002, 0x0011, 0xfffe, 0x0008, 0x0032, 0x0008, 0x0032, 0xfffd, 0x0000,
        0x0000, 0xfffc, 0x0012, 0x0064, 0xfffb, 0x0019, 0x0019, 0x0019, 0x0019, 0x001a,
        0x0032, 0xfffa, 0x001e, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x000c, 0x0004, 0x000d, 0x0002, 0x0019, 0x0001, 0x0019, 0x0001,
        0x0019, 0xfffe, 0x0008, 0x0032, 0x0008, 0x0032, 0xfffd, 0x000d, 0x0064, 0xfffc,
        0x0000, 0x0000, 0xfffb, 0x0019, 0x0032, 0x0019, 0x0032, 0xfffa, 0x001e, 0x0019,
        0x001f, 0x004b, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0010, 0x0004, 0x0011, 0x0003, 0x0022, 0x0002, 0x0021, 0x0001,
        0x0019, 0x0001, 0x0019, 0xfffe, 0x0008, 0x0032, 0x0008, 0x0032, 0xfffd, 0x000d,
        0x0064, 0xfffc, 0x0013, 0x0064, 0xfffb, 0x0000, 0x0000, 0xfffa, 0x001e, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0008, 0x0004, 0x0008, 0x0003, 0x0011, 0x0001, 0x0008, 0x0001,
        0x0009, 0x0002, 0x0032, 0xfffe, 0x0008, 0x0032, 0x0008, 0x0032, 0xfffd, 0x000f,
        0x0064, 0xfffc, 0x0012, 0x0064, 0xfffb, 0x0019, 0x000f, 0x0019, 0x000f, 0x001a,
        0x0046, 0xfffa, 0x0000, 0x0000, 0xfff9,
    ],
    &[
        0xffff, 0x0000, 0x0000, 0xfffe, 0x0008, 0x0032, 0x0007, 0x0019, 0x0007, 0x0019,
        0xfffd, 0x000d, 0x0032, 0x000f, 0x0032, 0xfffc, 0x0013, 0x0064, 0xfffb, 0x0017,
        0x0032, 0x0017, 0x0032, 0xfffa, 0x0020, 0x0032, 0x001d, 0x0032, 0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0032, 0x0001, 0x0032, 0xfffe, 0x0007, 0x0019, 0x0007, 0x0019,
        0x0008, 0x0019, 0x0008, 0x0019, 0xfffd, 0x0000, 0x0000, 0xfffc, 0x0012, 0x0064,
        0xfffb, 0x0019, 0x0019, 0x0019, 0x0019, 0x001a, 0x0032, 0xfffa, 0x001e, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0021, 0x0001, 0x0021, 0x0002, 0x0022, 0xfffe, 0x0007, 0x0019,
        0x0007, 0x0019, 0x0008, 0x0019, 0x0008, 0x0019, 0xfffd, 0x000d, 0x0064, 0xfffc,
        0x0000, 0x0000, 0xfffb, 0x0019, 0x0032, 0x0019, 0x0032, 0xfffa, 0x001f, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0032, 0x0001, 0x0032, 0xfffe, 0x0007, 0x0019, 0x0007, 0x0019,
        0x0008, 0x0019, 0x0008, 0x0019, 0xfffd, 0x000d, 0x0032, 0x000f, 0x0032, 0xfffc,
        0x0013, 0x0064, 0xfffb, 0x0000, 0x0000, 0xfffa, 0x0020, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0019, 0x0001, 0x0019, 0x0002, 0x0032, 0xfffe, 0x0007, 0x0019,
        0x0007, 0x0019, 0x0008, 0x0019, 0x0008, 0x0019, 0xfffd, 0x000e, 0x0032, 0x000d,
        0x0032, 0xfffc, 0x0014, 0x0064, 0xfffb, 0x001a, 0x0064, 0xfffa, 0x0000, 0x0000,
        0xfff9,
    ],
    &[
        0xffff, 0x0000, 0x0000, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032, 0xfffd, 0x000c,
        0x000c, 0x000c, 0x000d, 0x000b, 0x0019, 0x000d, 0x0019, 0x000f, 0x0019, 0xfffc,
        0x0013, 0x0064, 0xfffb, 0x0017, 0x0032, 0x0017, 0x0032, 0xfffa, 0x0020, 0x0019,
        0x001d, 0x004b, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0032, 0x0004, 0x0032, 0xfffe, 0x0000, 0x0000, 0xfffd, 0x000d,
        0x0019, 0x000f, 0x0019, 0x000c, 0x0019, 0x000c, 0x0019, 0xfffc, 0x0013, 0x0064,
        0xfffb, 0x0017, 0x0032, 0x0017, 0x0032, 0xfffa, 0x0020, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0032, 0x0001, 0x0032, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032,
        0xfffd, 0x000c, 0x0019, 0x000c, 0x0019, 0x000d, 0x0032, 0xfffc, 0x0000, 0x0000,
        0xfffb, 0x001a, 0x0032, 0x0019, 0x0019, 0x0019, 0x0019, 0xfffa, 0x001f, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0064, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032, 0xfffd, 0x000b,
        0x0011, 0x000c, 0x0010, 0x000c, 0x0011, 0x000d, 0x0032, 0xfffc, 0x0013, 0x0032,
        0x0014, 0x0032, 0xfffb, 0x0000, 0x0000, 0xfffa, 0x0020, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0019, 0x0001, 0x0019, 0x0002, 0x0032, 0xfffe, 0x0007, 0x0032,
        0x0007, 0x0032, 0xfffd, 0x000b, 0x000d, 0x000c, 0x0006, 0x000c, 0x0006, 0x000f,
        0x0032, 0x000d, 0x0019, 0xfffc, 0x0014, 0x0064, 0xfffb, 0x001a, 0x0064, 0xfffa,
        0x0000, 0x0000, 0xfff9,
    ],
    &[
        0xffff, 0x0000, 0x0000, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032, 0xfffd, 0x000c,
        0x0021, 0x000c, 0x0021, 0x000f, 0x0022, 0xfffc, 0x0012, 0x0014, 0x0014, 0x0028,
        0x0013, 0x0028, 0xfffb, 0x0017, 0x0032, 0x0017, 0x0032, 0xfffa, 0x001d, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0032, 0x0004, 0x0032, 0xfffe, 0x0000, 0x0000, 0xfffd, 0x000c,
        0x0032, 0x000c, 0x0032, 0xfffc, 0x0013, 0x0021, 0x0014, 0x0021, 0x0012, 0x0022,
        0xfffb, 0x0017, 0x0032, 0x0017, 0x0032, 0xfffa, 0x001d, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0032, 0x0004, 0x0032, 0xfffe, 0x0008, 0x0032, 0x0008, 0x0032,
        0xfffd, 0x0000, 0x0000, 0xfffc, 0x0014, 0x0019, 0x0013, 0x0019, 0x0012, 0x0032,
        0xfffb, 0x0017, 0x0032, 0x0017, 0x0032, 0xfffa, 0x0020, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0032, 0x0001, 0x0032, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032,
        0xfffd, 0x000c, 0x0032, 0x000c, 0x0032, 0xfffc, 0x0012, 0x0019, 0x0013, 0x0032,
        0x0014, 0x0019, 0xfffb, 0x0000, 0x0000, 0xfffa, 0x0020, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0002, 0x0064, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032, 0xfffd, 0x000c,
        0x0032, 0x000c, 0x0032, 0xfffc, 0x0012, 0x0019, 0x0014, 0x0032, 0x0013, 0x0019,
        0xfffb, 0x0017, 0x0032, 0x001a, 0x0032, 0xfffa, 0x0000, 0x0000, 0xfff9,
    ],
    &[
        0xffff, 0x0000, 0x0000, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032, 0xfffd, 0x000c,
        0x0011, 0x000c, 0x0010, 0x000b, 0x0022, 0x000f, 0x0021, 0xfffc, 0x0012, 0x0064,
        0xfffb, 0x0019, 0x0019, 0x0019, 0x0019, 0x0017, 0x0019, 0x0017, 0x0019, 0xfffa,
        0x001d, 0x0064, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0032, 0x0004, 0x0032, 0xfffe, 0x0000, 0x0000, 0xfffd, 0x000c,
        0x0032, 0x000c, 0x0032, 0xfffc, 0x0012, 0x0064, 0xfffb, 0x0017, 0x0019, 0x0017,
        0x0019, 0x0019, 0x000f, 0x0019, 0x000a, 0x001a, 0x0019, 0xfffa, 0x001e, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0003, 0x0022, 0x0004, 0x0021, 0x0004, 0x0021, 0xfffe, 0x0008, 0x0032,
        0x0008, 0x0032, 0xfffd, 0x0000, 0x0000, 0xfffc, 0x0012, 0x0064, 0xfffb, 0x0017,
        0x0032, 0x0019, 0x000f, 0x0019, 0x000a, 0x001a, 0x0019, 0xfffa, 0x001f, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0032, 0x0004, 0x0032, 0xfffe, 0x0008, 0x0032, 0x0008, 0x0032,
        0xfffd, 0x000d, 0x0064, 0xfffc, 0x0000, 0x0000, 0xfffb, 0x0017, 0x000d, 0x0017,
        0x000c, 0x0019, 0x0019, 0x0019, 0x0019, 0x001a, 0x0019, 0xfffa, 0x001f, 0x0064,
        0xfff9,
    ],
    &[
        0xffff, 0x0002, 0x0064, 0xfffe, 0x0000, 0x0000, 0xfffd, 0x000f, 0x0064, 0xfffc,
        0x0013, 0x0032, 0x0012, 0x0032, 0xfffb, 0x0017, 0x000d, 0x0017, 0x000c, 0x001a,
        0x0032, 0x0019, 0x000f, 0x0019, 0x000a, 0xfffa, 0x0000, 0x0000, 0xfff9,
    ],
    &[
        0xffff, 0x0000, 0x0000, 0xfffe, 0x0007, 0x0032, 0x0007, 0x0032, 0xfffd, 0x000c,
        0x0011, 0x000c, 0x0011, 0x000b, 0x0021, 0x000d, 0x0021, 0xfffc, 0x0013, 0x0064,
        0xfffb, 0x0017, 0x0032, 0x0017, 0x0032, 0xfffa, 0x001e, 0x0019, 0x0020, 0x0019,
        0x001d, 0x0032, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0032, 0x0004, 0x0032, 0xfffe, 0x0000, 0x0000, 0xfffd, 0x000c,
        0x0032, 0x000c, 0x0032, 0xfffc, 0x0012, 0x0064, 0xfffb, 0x0017, 0x0032, 0x0017,
        0x0032, 0xfffa, 0x0020, 0x0019, 0x001d, 0x0019, 0x001e, 0x0019, 0x001f, 0x0019,
        0xfff9,
    ],
    &[
        0xffff, 0x0003, 0x0032, 0x0004, 0x0019, 0x0004, 0x0019, 0xfffe, 0x0008, 0x0032,
        0x0008, 0x0032, 0xfffd, 0x0000, 0x0000, 0xfffc, 0x0012, 0x0064, 0xfffb, 0x0017,
        0x0032, 0x0017, 0x0032, 0xfffa, 0x0020, 0x000c, 0x001d, 0x000d, 0x001e, 0x0032,
        0x001f, 0x0019, 0xfff9,
    ],
    &[
        0xffff, 0x0004, 0x0019, 0x0004, 0x0019, 0x0001, 0x0032, 0xfffe, 0x0008, 0x0032,
        0x0008, 0x0032, 0xfffd, 0x000d, 0x0064, 0xfffc, 0x0000, 0x0000, 0xfffb, 0x0019,
        0x0064, 0xfffa, 0x001d, 0x0019, 0x001f, 0x0032, 0x0020, 0x0019, 0xfff9,
    ],
    &[
        0xffff, 0x0001, 0x0032, 0x0001, 0x0032, 0xfffe, 0x0000, 0x0000, 0xfffd, 0x000d,
        0x0064, 0xfffc, 0x0013, 0x0064, 0xfffb, 0x0000, 0x0000, 0xfffa, 0x001d, 0x0019,
        0x0020, 0x0032, 0x001f, 0x000d, 0x001e, 0x000c, 0xfff9,
    ],
];

/// Shipped default picked-wipe parameters, one entry per wipe id (0..=34).
pub const DEFAULT_WIPE_PARAMS: [WipeParam; WIPE_ID_COUNT] = [
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 5, post_band: 5, next_scene: 5 },
    WipeParam { target_band: 6, post_band: 5, next_scene: 6 },
    WipeParam { target_band: 6, post_band: 5, next_scene: 3 },
    WipeParam { target_band: 6, post_band: 7, next_scene: 2 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 3, post_band: 3, next_scene: 1 },
    WipeParam { target_band: 5, post_band: 5, next_scene: 3 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 2, post_band: 2, next_scene: 1 },
    WipeParam { target_band: 1, post_band: 1, next_scene: 2 },
    WipeParam { target_band: 3, post_band: 4, next_scene: 4 },
    WipeParam { target_band: 2, post_band: 3, next_scene: 5 },
    WipeParam { target_band: 2, post_band: 3, next_scene: 6 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 7, post_band: 7, next_scene: 3 },
    WipeParam { target_band: 2, post_band: 2, next_scene: 5 },
    WipeParam { target_band: 1, post_band: 1, next_scene: 6 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 1, post_band: 1, next_scene: 1 },
    WipeParam { target_band: 7, post_band: 6, next_scene: 3 },
    WipeParam { target_band: 6, post_band: 6, next_scene: 4 },
    WipeParam { target_band: 7, post_band: 7, next_scene: 6 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 2, post_band: 2, next_scene: 1 },
    WipeParam { target_band: 6, post_band: 6, next_scene: 3 },
    WipeParam { target_band: 5, post_band: 5, next_scene: 4 },
    WipeParam { target_band: 3, post_band: 3, next_scene: 5 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
    WipeParam { target_band: 0, post_band: 0, next_scene: 0 },
];

/// Shipped default wipe placement steps, one slice per wipe id (id 0 has
/// none); steps run in order until the slice ends.
pub const DEFAULT_WIPE_ROWS: [&[WipeEntry]; WIPE_ID_COUNT] = [
    &[],
    &[
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 306, dy: 238 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 322, dy: 235 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 322, dy: 233 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 326, dy: 232 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 332, dy: 227 },
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 339, dy: 223 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 345, dy: 223 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 358, dy: 222 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 356, dy: 221 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 361, dy: 221 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 366, dy: 217 },
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 372, dy: 215 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 377, dy: 215 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 387, dy: 213 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 385, dy: 213 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 390, dy: 213 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 311, dy: 242 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 313, dy: 244 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 324, dy: 240 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 340, dy: 240 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 342, dy: 241 },
        WipeEntry { obj_index: 0x0001, mirror: false, dx: 345, dy: 243 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 355, dy: 240 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 368, dy: 237 },
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 369, dy: 234 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 377, dy: 236 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 389, dy: 232 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 389, dy: 231 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 395, dy: 231 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 400, dy: 227 },
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 408, dy: 227 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 415, dy: 229 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 427, dy: 227 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 426, dy: 226 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 431, dy: 227 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 435, dy: 224 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 310, dy: 242 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 315, dy: 244 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 323, dy: 241 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 339, dy: 241 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 340, dy: 242 },
        WipeEntry { obj_index: 0x0001, mirror: false, dx: 341, dy: 245 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 350, dy: 244 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 362, dy: 242 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 367, dy: 242 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 371, dy: 244 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 380, dy: 241 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 395, dy: 240 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 396, dy: 241 },
        WipeEntry { obj_index: 0x0001, mirror: false, dx: 398, dy: 244 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 407, dy: 243 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 420, dy: 240 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 428, dy: 241 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 430, dy: 242 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 441, dy: 239 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 456, dy: 238 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 459, dy: 238 },
        WipeEntry { obj_index: 0x0001, mirror: false, dx: 473, dy: 240 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 483, dy: 239 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 497, dy: 237 },
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 497, dy: 235 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 503, dy: 236 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 515, dy: 234 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 512, dy: 233 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 517, dy: 233 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 310, dy: 242 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 313, dy: 243 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 324, dy: 241 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 340, dy: 241 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 343, dy: 242 },
        WipeEntry { obj_index: 0x0001, mirror: false, dx: 346, dy: 245 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 356, dy: 245 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 369, dy: 243 },
        WipeEntry { obj_index: 0x001a, mirror: true, dx: 376, dy: 246 },
        WipeEntry { obj_index: 0x001b, mirror: true, dx: 382, dy: 248 },
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 386, dy: 247 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 394, dy: 250 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 407, dy: 252 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 406, dy: 251 },
        WipeEntry { obj_index: 0x001a, mirror: true, dx: 411, dy: 252 },
        WipeEntry { obj_index: 0x001b, mirror: true, dx: 417, dy: 253 },
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 422, dy: 252 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 429, dy: 254 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 442, dy: 255 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 441, dy: 254 },
        WipeEntry { obj_index: 0x001a, mirror: true, dx: 447, dy: 255 },
        WipeEntry { obj_index: 0x001b, mirror: true, dx: 452, dy: 255 },
    ],
    &[
        WipeEntry { obj_index: 0x000a, mirror: false, dx: 300, dy: 243 },
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 293, dy: 244 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 285, dy: 241 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 299, dy: 240 },
        WipeEntry { obj_index: 0x000c, mirror: false, dx: 297, dy: 241 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 300, dy: 239 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 305, dy: 241 },
        WipeEntry { obj_index: 0x0009, mirror: false, dx: 300, dy: 244 },
    ],
    &[
        WipeEntry { obj_index: 0x0010, mirror: false, dx: 300, dy: 243 },
        WipeEntry { obj_index: 0x0011, mirror: true, dx: 294, dy: 243 },
        WipeEntry { obj_index: 0x0000, mirror: true, dx: 285, dy: 241 },
        WipeEntry { obj_index: 0x0012, mirror: false, dx: 299, dy: 240 },
        WipeEntry { obj_index: 0x000f, mirror: false, dx: 299, dy: 241 },
        WipeEntry { obj_index: 0x0012, mirror: true, dx: 300, dy: 239 },
        WipeEntry { obj_index: 0x0000, mirror: false, dx: 305, dy: 241 },
        WipeEntry { obj_index: 0x0011, mirror: false, dx: 300, dy: 243 },
    ],
    &[
        WipeEntry { obj_index: 0x000b, mirror: false, dx: 446, dy: 252 },
        WipeEntry { obj_index: 0x0013, mirror: false, dx: 439, dy: 254 },
        WipeEntry { obj_index: 0x0014, mirror: false, dx: 433, dy: 253 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 424, dy: 252 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 419, dy: 252 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 413, dy: 249 },
        WipeEntry { obj_index: 0x000b, mirror: false, dx: 406, dy: 248 },
        WipeEntry { obj_index: 0x0013, mirror: false, dx: 399, dy: 250 },
        WipeEntry { obj_index: 0x0014, mirror: false, dx: 393, dy: 249 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 386, dy: 248 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 380, dy: 248 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 374, dy: 245 },
        WipeEntry { obj_index: 0x000b, mirror: false, dx: 367, dy: 245 },
        WipeEntry { obj_index: 0x0013, mirror: false, dx: 359, dy: 247 },
        WipeEntry { obj_index: 0x0014, mirror: false, dx: 353, dy: 246 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 346, dy: 247 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 341, dy: 248 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 334, dy: 244 },
        WipeEntry { obj_index: 0x000b, mirror: false, dx: 327, dy: 243 },
        WipeEntry { obj_index: 0x0013, mirror: false, dx: 322, dy: 245 },
        WipeEntry { obj_index: 0x0014, mirror: false, dx: 318, dy: 245 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 312, dy: 244 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 303, dy: 244 },
    ],
    &[
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 461, dy: 250 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 469, dy: 250 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 481, dy: 248 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 479, dy: 246 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 488, dy: 244 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 493, dy: 239 },
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 499, dy: 236 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 506, dy: 234 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 516, dy: 232 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 514, dy: 232 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 518, dy: 233 },
    ],
    &[
        WipeEntry { obj_index: 0x000a, mirror: false, dx: 454, dy: 255 },
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 447, dy: 256 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 439, dy: 253 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 453, dy: 252 },
        WipeEntry { obj_index: 0x000c, mirror: false, dx: 451, dy: 253 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 454, dy: 251 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 459, dy: 253 },
        WipeEntry { obj_index: 0x0009, mirror: false, dx: 454, dy: 256 },
    ],
    &[
        WipeEntry { obj_index: 0x0010, mirror: false, dx: 454, dy: 257 },
        WipeEntry { obj_index: 0x0011, mirror: true, dx: 448, dy: 257 },
        WipeEntry { obj_index: 0x0000, mirror: true, dx: 439, dy: 255 },
        WipeEntry { obj_index: 0x0012, mirror: false, dx: 453, dy: 254 },
        WipeEntry { obj_index: 0x000f, mirror: false, dx: 453, dy: 255 },
        WipeEntry { obj_index: 0x0012, mirror: true, dx: 454, dy: 253 },
        WipeEntry { obj_index: 0x0000, mirror: false, dx: 459, dy: 255 },
        WipeEntry { obj_index: 0x0011, mirror: false, dx: 454, dy: 257 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 503, dy: 233 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 492, dy: 235 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 485, dy: 235 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 487, dy: 235 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 477, dy: 236 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 469, dy: 239 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 455, dy: 238 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 450, dy: 236 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 444, dy: 237 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 435, dy: 239 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 426, dy: 238 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 427, dy: 238 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 418, dy: 238 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 410, dy: 241 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 399, dy: 240 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 394, dy: 238 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 390, dy: 239 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 381, dy: 240 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 368, dy: 238 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 370, dy: 238 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 361, dy: 239 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 353, dy: 242 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 346, dy: 242 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 341, dy: 241 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 336, dy: 244 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 325, dy: 246 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 325, dy: 246 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 315, dy: 243 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 316, dy: 243 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 307, dy: 243 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 297, dy: 245 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 289, dy: 243 },
    ],
    &[
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 515, dy: 235 },
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 522, dy: 233 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 515, dy: 235 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 511, dy: 237 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 504, dy: 237 },
        WipeEntry { obj_index: 0x001a, mirror: false, dx: 499, dy: 238 },
        WipeEntry { obj_index: 0x001b, mirror: false, dx: 494, dy: 241 },
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 491, dy: 241 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 482, dy: 244 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 477, dy: 249 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 470, dy: 249 },
        WipeEntry { obj_index: 0x001a, mirror: false, dx: 463, dy: 251 },
        WipeEntry { obj_index: 0x001b, mirror: false, dx: 457, dy: 255 },
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 447, dy: 256 },
    ],
    &[
        WipeEntry { obj_index: 0x000b, mirror: false, dx: 513, dy: 230 },
        WipeEntry { obj_index: 0x0013, mirror: false, dx: 506, dy: 232 },
        WipeEntry { obj_index: 0x0014, mirror: false, dx: 502, dy: 230 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 495, dy: 230 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 489, dy: 230 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 485, dy: 226 },
        WipeEntry { obj_index: 0x0020, mirror: false, dx: 477, dy: 224 },
        WipeEntry { obj_index: 0x000e, mirror: false, dx: 480, dy: 224 },
        WipeEntry { obj_index: 0x001e, mirror: false, dx: 478, dy: 220 },
        WipeEntry { obj_index: 0x001f, mirror: false, dx: 481, dy: 221 },
        WipeEntry { obj_index: 0x0020, mirror: false, dx: 475, dy: 215 },
        WipeEntry { obj_index: 0x000e, mirror: false, dx: 479, dy: 217 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 502, dy: 232 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 491, dy: 231 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 492, dy: 231 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 484, dy: 232 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 475, dy: 234 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 467, dy: 232 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 463, dy: 230 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 457, dy: 230 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 449, dy: 231 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 439, dy: 228 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 441, dy: 228 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 443, dy: 229 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 438, dy: 230 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 434, dy: 225 },
        WipeEntry { obj_index: 0x000b, mirror: false, dx: 428, dy: 222 },
        WipeEntry { obj_index: 0x0013, mirror: false, dx: 421, dy: 223 },
        WipeEntry { obj_index: 0x0014, mirror: false, dx: 414, dy: 219 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 407, dy: 216 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 401, dy: 215 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 394, dy: 210 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 502, dy: 232 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 491, dy: 231 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 492, dy: 231 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 484, dy: 232 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 475, dy: 234 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 467, dy: 232 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 463, dy: 230 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 457, dy: 230 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 449, dy: 231 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 439, dy: 228 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 441, dy: 228 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 443, dy: 229 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 438, dy: 230 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 434, dy: 225 },
    ],
    &[
        WipeEntry { obj_index: 0x000a, mirror: false, dx: 522, dy: 233 },
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 515, dy: 234 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 507, dy: 231 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 521, dy: 230 },
        WipeEntry { obj_index: 0x000c, mirror: false, dx: 519, dy: 231 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 522, dy: 229 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 527, dy: 231 },
        WipeEntry { obj_index: 0x0009, mirror: false, dx: 522, dy: 234 },
    ],
    &[
        WipeEntry { obj_index: 0x0010, mirror: false, dx: 522, dy: 233 },
        WipeEntry { obj_index: 0x0011, mirror: true, dx: 516, dy: 233 },
        WipeEntry { obj_index: 0x0000, mirror: true, dx: 507, dy: 231 },
        WipeEntry { obj_index: 0x0012, mirror: false, dx: 521, dy: 230 },
        WipeEntry { obj_index: 0x000f, mirror: false, dx: 521, dy: 231 },
        WipeEntry { obj_index: 0x0012, mirror: true, dx: 522, dy: 229 },
        WipeEntry { obj_index: 0x0000, mirror: false, dx: 527, dy: 231 },
        WipeEntry { obj_index: 0x0011, mirror: false, dx: 522, dy: 233 },
    ],
    &[
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 481, dy: 218 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 487, dy: 220 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 500, dy: 223 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 499, dy: 223 },
        WipeEntry { obj_index: 0x001a, mirror: true, dx: 504, dy: 224 },
        WipeEntry { obj_index: 0x001b, mirror: true, dx: 507, dy: 227 },
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 509, dy: 226 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 514, dy: 231 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 521, dy: 233 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 521, dy: 232 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 459, dy: 218 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 448, dy: 220 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 437, dy: 217 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 438, dy: 217 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 427, dy: 217 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 418, dy: 217 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 410, dy: 214 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 407, dy: 212 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 400, dy: 213 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 394, dy: 212 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 395, dy: 212 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 387, dy: 212 },
    ],
    &[
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 473, dy: 220 },
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 479, dy: 217 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 472, dy: 219 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 468, dy: 221 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 461, dy: 220 },
        WipeEntry { obj_index: 0x001a, mirror: false, dx: 456, dy: 221 },
        WipeEntry { obj_index: 0x001b, mirror: false, dx: 450, dy: 223 },
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 448, dy: 222 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 442, dy: 225 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 442, dy: 228 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 436, dy: 228 },
    ],
    &[
        WipeEntry { obj_index: 0x000a, mirror: false, dx: 480, dy: 219 },
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 473, dy: 220 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 465, dy: 217 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 479, dy: 216 },
        WipeEntry { obj_index: 0x000c, mirror: false, dx: 477, dy: 217 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 480, dy: 215 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 485, dy: 217 },
        WipeEntry { obj_index: 0x0009, mirror: false, dx: 480, dy: 220 },
    ],
    &[
        WipeEntry { obj_index: 0x0010, mirror: false, dx: 480, dy: 219 },
        WipeEntry { obj_index: 0x0011, mirror: true, dx: 474, dy: 219 },
        WipeEntry { obj_index: 0x0000, mirror: true, dx: 465, dy: 217 },
        WipeEntry { obj_index: 0x0012, mirror: false, dx: 479, dy: 216 },
        WipeEntry { obj_index: 0x000f, mirror: false, dx: 479, dy: 217 },
        WipeEntry { obj_index: 0x0012, mirror: true, dx: 480, dy: 215 },
        WipeEntry { obj_index: 0x0000, mirror: false, dx: 485, dy: 217 },
        WipeEntry { obj_index: 0x0011, mirror: false, dx: 480, dy: 219 },
    ],
    &[
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 395, dy: 212 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 388, dy: 214 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 385, dy: 216 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 379, dy: 214 },
        WipeEntry { obj_index: 0x001a, mirror: false, dx: 375, dy: 215 },
        WipeEntry { obj_index: 0x001b, mirror: false, dx: 369, dy: 217 },
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 367, dy: 215 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 360, dy: 217 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 357, dy: 220 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 351, dy: 219 },
        WipeEntry { obj_index: 0x001a, mirror: false, dx: 347, dy: 220 },
        WipeEntry { obj_index: 0x001b, mirror: false, dx: 342, dy: 225 },
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 340, dy: 224 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 335, dy: 227 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 332, dy: 231 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 326, dy: 230 },
        WipeEntry { obj_index: 0x001a, mirror: false, dx: 321, dy: 231 },
        WipeEntry { obj_index: 0x001b, mirror: false, dx: 316, dy: 236 },
        WipeEntry { obj_index: 0x001c, mirror: false, dx: 315, dy: 234 },
        WipeEntry { obj_index: 0x001d, mirror: false, dx: 309, dy: 236 },
        WipeEntry { obj_index: 0x0018, mirror: false, dx: 308, dy: 240 },
        WipeEntry { obj_index: 0x0019, mirror: false, dx: 303, dy: 241 },
        WipeEntry { obj_index: 0x001b, mirror: false, dx: 301, dy: 242 },
    ],
    &[
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 396, dy: 212 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 402, dy: 214 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 415, dy: 216 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 413, dy: 216 },
        WipeEntry { obj_index: 0x001a, mirror: true, dx: 418, dy: 217 },
        WipeEntry { obj_index: 0x001b, mirror: true, dx: 422, dy: 220 },
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 423, dy: 219 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 429, dy: 221 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 437, dy: 225 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 434, dy: 226 },
        WipeEntry { obj_index: 0x0009, mirror: false, dx: 435, dy: 229 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 440, dy: 226 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 444, dy: 227 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 445, dy: 230 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 455, dy: 229 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 471, dy: 228 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 473, dy: 229 },
        WipeEntry { obj_index: 0x0001, mirror: false, dx: 474, dy: 232 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 488, dy: 232 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 499, dy: 229 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 506, dy: 231 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 505, dy: 231 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 519, dy: 231 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 519, dy: 231 },
    ],
    &[
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 400, dy: 211 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 406, dy: 212 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 409, dy: 214 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 422, dy: 212 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 438, dy: 212 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 442, dy: 214 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 437, dy: 215 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 449, dy: 213 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 457, dy: 214 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 458, dy: 214 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 473, dy: 214 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 476, dy: 217 },
    ],
    &[
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 396, dy: 212 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 402, dy: 214 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 415, dy: 216 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 413, dy: 216 },
        WipeEntry { obj_index: 0x001a, mirror: true, dx: 418, dy: 217 },
        WipeEntry { obj_index: 0x001b, mirror: true, dx: 422, dy: 220 },
        WipeEntry { obj_index: 0x001c, mirror: true, dx: 423, dy: 219 },
        WipeEntry { obj_index: 0x001d, mirror: true, dx: 429, dy: 221 },
        WipeEntry { obj_index: 0x0018, mirror: true, dx: 437, dy: 225 },
        WipeEntry { obj_index: 0x0019, mirror: true, dx: 434, dy: 226 },
    ],
    &[
        WipeEntry { obj_index: 0x000a, mirror: false, dx: 395, dy: 213 },
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 388, dy: 214 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 380, dy: 211 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 394, dy: 210 },
        WipeEntry { obj_index: 0x000c, mirror: false, dx: 392, dy: 211 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 395, dy: 209 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 400, dy: 211 },
        WipeEntry { obj_index: 0x0009, mirror: false, dx: 395, dy: 214 },
    ],
    &[
        WipeEntry { obj_index: 0x0010, mirror: false, dx: 395, dy: 213 },
        WipeEntry { obj_index: 0x0011, mirror: true, dx: 389, dy: 213 },
        WipeEntry { obj_index: 0x0000, mirror: true, dx: 380, dy: 211 },
        WipeEntry { obj_index: 0x0012, mirror: false, dx: 394, dy: 210 },
        WipeEntry { obj_index: 0x000f, mirror: false, dx: 394, dy: 214 },
        WipeEntry { obj_index: 0x0012, mirror: true, dx: 395, dy: 209 },
        WipeEntry { obj_index: 0x0000, mirror: false, dx: 400, dy: 211 },
        WipeEntry { obj_index: 0x0011, mirror: false, dx: 395, dy: 213 },
    ],
    &[
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 414, dy: 228 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 405, dy: 230 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 396, dy: 229 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 394, dy: 229 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 384, dy: 229 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 375, dy: 232 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 368, dy: 232 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 364, dy: 231 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 359, dy: 232 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 350, dy: 234 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 342, dy: 234 },
        WipeEntry { obj_index: 0x0007, mirror: true, dx: 343, dy: 234 },
        WipeEntry { obj_index: 0x0008, mirror: true, dx: 334, dy: 236 },
        WipeEntry { obj_index: 0x0001, mirror: true, dx: 324, dy: 239 },
        WipeEntry { obj_index: 0x0002, mirror: true, dx: 315, dy: 239 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 311, dy: 238 },
        WipeEntry { obj_index: 0x0004, mirror: true, dx: 306, dy: 241 },
        WipeEntry { obj_index: 0x0005, mirror: true, dx: 299, dy: 243 },
        WipeEntry { obj_index: 0x0006, mirror: true, dx: 291, dy: 242 },
    ],
    &[
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 440, dy: 226 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 444, dy: 227 },
        WipeEntry { obj_index: 0x0005, mirror: false, dx: 445, dy: 230 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 455, dy: 229 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 471, dy: 228 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 473, dy: 229 },
        WipeEntry { obj_index: 0x0001, mirror: false, dx: 474, dy: 232 },
        WipeEntry { obj_index: 0x0002, mirror: false, dx: 488, dy: 232 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 499, dy: 229 },
        WipeEntry { obj_index: 0x0004, mirror: false, dx: 506, dy: 231 },
        WipeEntry { obj_index: 0x0006, mirror: false, dx: 505, dy: 231 },
        WipeEntry { obj_index: 0x0007, mirror: false, dx: 519, dy: 231 },
        WipeEntry { obj_index: 0x0008, mirror: false, dx: 519, dy: 231 },
    ],
    &[
        WipeEntry { obj_index: 0x000b, mirror: true, dx: 441, dy: 221 },
        WipeEntry { obj_index: 0x0013, mirror: true, dx: 450, dy: 223 },
        WipeEntry { obj_index: 0x0014, mirror: true, dx: 467, dy: 223 },
        WipeEntry { obj_index: 0x0015, mirror: true, dx: 465, dy: 222 },
        WipeEntry { obj_index: 0x0016, mirror: true, dx: 476, dy: 219 },
    ],
    &[
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 434, dy: 225 },
        WipeEntry { obj_index: 0x000b, mirror: false, dx: 428, dy: 222 },
        WipeEntry { obj_index: 0x0013, mirror: false, dx: 421, dy: 223 },
        WipeEntry { obj_index: 0x0014, mirror: false, dx: 414, dy: 219 },
        WipeEntry { obj_index: 0x0015, mirror: false, dx: 407, dy: 216 },
        WipeEntry { obj_index: 0x0016, mirror: false, dx: 401, dy: 215 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 394, dy: 210 },
    ],
    &[
        WipeEntry { obj_index: 0x000a, mirror: false, dx: 435, dy: 228 },
        WipeEntry { obj_index: 0x0009, mirror: true, dx: 428, dy: 229 },
        WipeEntry { obj_index: 0x0003, mirror: true, dx: 420, dy: 226 },
        WipeEntry { obj_index: 0x0017, mirror: false, dx: 434, dy: 225 },
        WipeEntry { obj_index: 0x000c, mirror: false, dx: 432, dy: 226 },
        WipeEntry { obj_index: 0x0017, mirror: true, dx: 435, dy: 224 },
        WipeEntry { obj_index: 0x0003, mirror: false, dx: 440, dy: 226 },
        WipeEntry { obj_index: 0x0009, mirror: false, dx: 435, dy: 229 },
    ],
    &[
        WipeEntry { obj_index: 0x0010, mirror: false, dx: 435, dy: 228 },
        WipeEntry { obj_index: 0x0011, mirror: true, dx: 429, dy: 228 },
        WipeEntry { obj_index: 0x0000, mirror: true, dx: 420, dy: 226 },
        WipeEntry { obj_index: 0x0012, mirror: false, dx: 434, dy: 225 },
        WipeEntry { obj_index: 0x000f, mirror: false, dx: 434, dy: 226 },
        WipeEntry { obj_index: 0x0012, mirror: true, dx: 435, dy: 224 },
        WipeEntry { obj_index: 0x0000, mirror: false, dx: 440, dy: 226 },
        WipeEntry { obj_index: 0x0011, mirror: false, dx: 435, dy: 228 },
    ],
];

/// Shipped default wipe ids per scene (1..=6): used while stable on the base
/// scene and while the wipe moves away.
pub const DEFAULT_SCENE_WIPES: [SceneWipeIds; SCENE_COUNT] = [
    SceneWipeIds { stable: 6, transition: 5 },
    SceneWipeIds { stable: 10, transition: 9 },
    SceneWipeIds { stable: 17, transition: 16 },
    SceneWipeIds { stable: 22, transition: 21 },
    SceneWipeIds { stable: 28, transition: 27 },
    SceneWipeIds { stable: 34, transition: 33 },
];

/// Encodes the recipe-pool section: 17-byte records in pool order.
pub(crate) fn encode_recipes(recipes: &[Recipe]) -> Vec<u8> {
    let mut out = Vec::with_capacity(recipes.len() * 17);
    for recipe in recipes {
        out.extend_from_slice(&recipe.id.to_le_bytes());
        out.push(recipe.weight);
        out.push(recipe.gate_scene);
        out.push(recipe.gate_band as u8);
        out.push(recipe.commit_scene);
        out.push(recipe.commit_band as u8);
        out.push(recipe.cost as u8);
        out.push(recipe.slot_lo as u8);
        out.push(recipe.slot_hi as u8);
        out.push(recipe.special as u8);
        out.extend_from_slice(&recipe.flags.to_le_bytes());
        out.extend_from_slice(&recipe.state.to_le_bytes());
        out.push(recipe.type_id);
        out.push(recipe.sub_id);
    }
    out
}

/// Encodes the transition matrix as 36 `u16` words in `[from][to]` order.
pub(crate) fn encode_transition(matrix: &[[u16; SCENE_COUNT]; SCENE_COUNT]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SCENE_COUNT * SCENE_COUNT * 2);
    for row in matrix {
        for &cell in row {
            out.extend_from_slice(&cell.to_le_bytes());
        }
    }
    out
}

/// Encodes the option lists: a count, then each list as length plus words.
pub(crate) fn encode_option_lists(lists: &[&[u16]]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(lists.len() as u16).to_le_bytes());
    for &list in lists {
        out.extend_from_slice(&(list.len() as u16).to_le_bytes());
        for &word in list {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    out
}

/// Encodes the wipe parameters as one 3-byte record per wipe id.
pub(crate) fn encode_wipe_params(params: &[WipeParam]) -> Vec<u8> {
    let mut out = Vec::with_capacity(params.len() * 3);
    for param in params {
        out.push(param.target_band);
        out.push(param.post_band);
        out.push(param.next_scene);
    }
    out
}

/// Encodes the wipe tables: a count plus 6-byte entries per wipe id, with
/// the mirror flag packed into the entry word's high bit.
pub(crate) fn encode_wipe_rows(tables: &[&[WipeEntry]]) -> Vec<u8> {
    let mut out = Vec::new();
    for &entries in tables {
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for entry in entries {
            let word =
                (entry.obj_index & 0x7fff) | if entry.mirror { 0x8000 } else { 0 };
            out.extend_from_slice(&word.to_le_bytes());
            out.extend_from_slice(&entry.dx.to_le_bytes());
            out.extend_from_slice(&entry.dy.to_le_bytes());
        }
    }
    out
}

/// Encodes the scene wipe ids as one (stable, transition) byte pair per scene.
pub(crate) fn encode_scene_wipes(wipes: &[SceneWipeIds; SCENE_COUNT]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SCENE_COUNT * 2);
    for ids in wipes {
        out.push(ids.stable);
        out.push(ids.transition);
    }
    out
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
                        self.sprite = self.row_entry(ids.stable as u16, self.band);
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
                    ids.stable
                } else {
                    ids.transition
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
        assert_eq!(
            tables.scene_wipe_ids(1),
            Some(SceneWipeIds {
                stable: 6,
                transition: 5
            })
        );
        assert_eq!(
            tables.scene_wipe_ids(6),
            Some(SceneWipeIds {
                stable: 34,
                transition: 33
            })
        );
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
