//! Content tables: the `ATBL` tagged-section container plus every section's
//! typed row records, decoders, and encoders. This is the shared format layer
//! — the runtime decodes injected packs through it and the default pack (and
//! a future editor) encode sections with it, so byte layout lives in exactly
//! one place. No pack content ships here; defaults live with the pack.

use alloc::string::String;
use alloc::vec::Vec;

use crate::error::Error;

// Scene count and wipe-table count are fixed by the v1 table layout.
/// Scenes are numbered 1..=SCENE_COUNT in the content tables.
pub const SCENE_COUNT: usize = 6;
/// Number of wipe tables, indexed by wipe id.
pub const WIPE_ID_COUNT: usize = 35;
/// Record state bit: armed (in the current playlist, not yet run).
pub const ARMED: u16 = 0x8000;

pub const MAGIC: [u8; 4] = *b"ATBL";
pub const VERSION: u16 = 1;
pub const HEADER_LEN: usize = 8;
pub const SECTION_HEADER_LEN: usize = 8;
const MAX_SECTIONS: usize = 1024;

// Section tags known to the runtime; unknown tags are preserved verbatim.
pub const TAG_TRANSITION_MATRIX: [u8; 4] = *b"TRAN";
pub const TAG_OPTION_LISTS: [u8; 4] = *b"OPTL";
pub const TAG_WIPE_PARAMS: [u8; 4] = *b"WPAR";
pub const TAG_WIPE_ROWS: [u8; 4] = *b"WROW";
pub const TAG_SCENE_WIPE_IDS: [u8; 4] = *b"SWID";
pub const TAG_RECIPE_POOL: [u8; 4] = *b"RECP";
pub const TAG_ADS_REGISTRY: [u8; 4] = *b"ADSR";
pub const TAG_BACKGROUND_MOVIES: [u8; 4] = *b"BMOV";
pub const TAG_WAVE_FRAME_TRACKS: [u8; 4] = *b"WFRM";
pub const TAG_DEFAULT_PALETTE: [u8; 4] = *b"DPAL";
pub const TAG_GRAY_RAMP: [u8; 4] = *b"GRAM";
pub const TAG_FILE_NAMES: [u8; 4] = *b"FILR";
pub const TAG_STING_SOUND: [u8; 4] = *b"STIN";
pub const TAG_PROPS: [u8; 4] = *b"PROP";
pub const TAG_WAVE_ZONES: [u8; 4] = *b"WZON";
pub const TAG_SCENERY: [u8; 4] = *b"SCNY";
pub const TAG_PARAM: [u8; 4] = *b"PARM";

/// Engine-convention parameter key: the day-driven overlay anchors — two
/// scene-relative `(dx, dy)` i32 pairs, one per layout variant. The
/// shipped pack uses it for its shore-foam band; a pack without that
/// feature omits the key, and packs may carry unknown keys for features
/// this engine version does not know.
pub const PARAM_DAY_OVERLAY_ANCHORS: u16 = 1;

/// Engine-convention parameter key: the sprite-overlay anchors — a
/// count byte followed by per-id records (`sprite u16, dx, dy, w, h`
/// i32). The shipped pack uses it for its four seasonal holiday
/// sprites, picked by id 1..=4; a pack without that feature omits the
/// key.
pub const PARAM_SPRITE_OVERLAY_ANCHORS: u16 = 2;

/// One tagged payload inside a table container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub tag: [u8; 4],
    pub data: Vec<u8>,
}

/// Ordered collection of sections; lookup is by tag, iteration order is the
/// insertion order (encoding sorts by tag for canonical output).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    sections: Vec<Section>,
}

impl Tables {
    pub fn parse(blob: &[u8]) -> Result<Self, Error> {
        if blob.len() < HEADER_LEN || blob[..4] != MAGIC {
            return Err(Error::InvalidTables);
        }
        let version = u16::from_le_bytes([blob[4], blob[5]]);
        if version != VERSION {
            return Err(Error::InvalidTables);
        }
        let count = u16::from_le_bytes([blob[6], blob[7]]) as usize;
        // Real packs carry ~a dozen sections; the cap keeps the linear
        // duplicate-tag scan below cheap on untrusted input.
        if count > MAX_SECTIONS.min((blob.len() - HEADER_LEN) / SECTION_HEADER_LEN) {
            return Err(Error::InvalidTables);
        }
        let mut sections: Vec<Section> = Vec::with_capacity(count);
        let mut cursor = HEADER_LEN;
        for _ in 0..count {
            let header_end = cursor
                .checked_add(SECTION_HEADER_LEN)
                .ok_or(Error::InvalidTables)?;
            if header_end > blob.len() {
                return Err(Error::InvalidTables);
            }
            let tag = [
                blob[cursor],
                blob[cursor + 1],
                blob[cursor + 2],
                blob[cursor + 3],
            ];
            let len = u32::from_le_bytes([
                blob[cursor + 4],
                blob[cursor + 5],
                blob[cursor + 6],
                blob[cursor + 7],
            ]) as usize;
            let end = header_end.checked_add(len).ok_or(Error::InvalidTables)?;
            if end > blob.len() {
                return Err(Error::InvalidTables);
            }
            if sections.iter().any(|section| section.tag == tag) {
                return Err(Error::InvalidTables);
            }
            sections.push(Section {
                tag,
                data: blob[header_end..end].to_vec(),
            });
            cursor = end;
        }
        if cursor != blob.len() {
            return Err(Error::InvalidTables);
        }
        Ok(Self { sections })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut ordered = self.sections.clone();
        for i in 1..ordered.len() {
            let mut j = i;
            while j > 0 && ordered[j].tag < ordered[j - 1].tag {
                ordered.swap(j, j - 1);
                j -= 1;
            }
        }
        // Container limits: sections beyond u16::MAX and data beyond u32::MAX
        // are truncated on encode; shipped and edited packs stay well within
        // both limits.
        let count = u16::try_from(ordered.len()).unwrap_or(u16::MAX) as usize;
        let mut out = Vec::with_capacity(HEADER_LEN);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(count as u16).to_le_bytes());
        for section in ordered.iter().take(count) {
            let len = u32::try_from(section.data.len()).unwrap_or(u32::MAX) as usize;
            out.extend_from_slice(&section.tag);
            out.extend_from_slice(&(len as u32).to_le_bytes());
            out.extend_from_slice(&section.data[..len]);
        }
        out
    }

    /// Replaces sections present in `other`; keeps everything else.
    pub fn merge(&mut self, other: &Tables) {
        for section in &other.sections {
            match self
                .sections
                .iter_mut()
                .find(|entry| entry.tag == section.tag)
            {
                Some(entry) => entry.data = section.data.clone(),
                None => self.sections.push(section.clone()),
            }
        }
    }

    pub fn section(&self, tag: [u8; 4]) -> Option<&[u8]> {
        self.sections
            .iter()
            .find(|section| section.tag == tag)
            .map(|section| section.data.as_slice())
    }

    pub fn set_section(&mut self, tag: [u8; 4], data: Vec<u8>) {
        match self.sections.iter_mut().find(|section| section.tag == tag) {
            Some(section) => section.data = data,
            None => self.sections.push(Section { tag, data }),
        }
    }

    pub fn len(&self) -> usize {
        self.sections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }
}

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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

/// The scene transition option index per ordered pair: zero on the
/// diagonal, then a running rank over the off-diagonal cells. Used when
/// a blob omits the transition matrix section.
fn generated_transition() -> [[u16; SCENE_COUNT]; SCENE_COUNT] {
    let mut matrix = [[0u16; SCENE_COUNT]; SCENE_COUNT];
    let mut rank = 0u16;
    for from in 0..SCENE_COUNT {
        for to in 0..SCENE_COUNT {
            if from != to {
                rank += 1;
                matrix[from][to] = rank;
            }
        }
    }
    matrix
}

/// Pairs the pure row-table selector wipes (all-zero params, wipe id
/// non-zero) to scenes in ascending id order: six pairs, each pair's
/// lower id incoming and upper id stable. Used when a blob omits the
/// scene wipe ids section.
fn generated_scene_wipes(params: &[WipeParam]) -> Option<[SceneWipeIds; SCENE_COUNT]> {
    let mut selectors = [0usize; 2 * SCENE_COUNT];
    let mut count = 0usize;
    for (id, param) in params.iter().enumerate() {
        if id != 0 && param.target_band == 0 && param.post_band == 0 && param.next_scene == 0 {
            if count == selectors.len() {
                return None;
            }
            selectors[count] = id;
            count += 1;
        }
    }
    if count != selectors.len() {
        return None;
    }
    let mut wipes = [SceneWipeIds::default(); SCENE_COUNT];
    for (scene, ids) in wipes.iter_mut().enumerate() {
        *ids = SceneWipeIds {
            transition: selectors[2 * scene] as u8,
            stable: selectors[2 * scene + 1] as u8,
        };
    }
    Some(wipes)
}

impl ScheduleTables {
    /// Validates section sizes and cross-references; any mismatch is an
    /// `InvalidTables` error. A blob that omits the transition matrix or
    /// the scene wipe ids gets them generated from format structure
    /// (pair ranking; selector wipe pairs) instead.
    pub fn from_tables(tables: &Tables) -> Result<Self, Error> {
        let recipes = parse_recipes(
            tables
                .section(TAG_RECIPE_POOL)
                .ok_or(Error::InvalidTables)?,
        )?;
        let transition = match tables.section(TAG_TRANSITION_MATRIX) {
            Some(transition_bytes) => {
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
                transition
            }
            None => generated_transition(),
        };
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
        let scene_wipes = match tables.section(TAG_SCENE_WIPE_IDS) {
            Some(section) => parse_scene_wipes(section)?,
            None => generated_scene_wipes(&wipe_params).ok_or(Error::InvalidTables)?,
        };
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

/// Decodes the wipe-params section: one (target band, post band, next
/// scene) triple per wipe id.
pub fn parse_wipe_params(section: &[u8]) -> Result<Vec<WipeParam>, Error> {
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

/// Encodes the recipe-pool section: 17-byte records in pool order.
pub fn encode_recipes(recipes: &[Recipe]) -> Vec<u8> {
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
pub fn encode_transition(matrix: &[[u16; SCENE_COUNT]; SCENE_COUNT]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SCENE_COUNT * SCENE_COUNT * 2);
    for row in matrix {
        for &cell in row {
            out.extend_from_slice(&cell.to_le_bytes());
        }
    }
    out
}

/// Encodes the option lists: a count, then each list as length plus words.
pub fn encode_option_lists(lists: &[&[u16]]) -> Vec<u8> {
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
pub fn encode_wipe_params(params: &[WipeParam]) -> Vec<u8> {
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
pub fn encode_wipe_rows(tables: &[&[WipeEntry]]) -> Vec<u8> {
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
pub fn encode_scene_wipes(wipes: &[SceneWipeIds; SCENE_COUNT]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SCENE_COUNT * 2);
    for ids in wipes {
        out.push(ids.stable);
        out.push(ids.transition);
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackgroundMovies {
    pub day: [String; 3],
    pub night: String,
    pub intro: String,
}

/// Shipped backdrop movie names: three random day variants, the night
/// backdrop, and the startup intro.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BackgroundMovieNames {
    pub day: [&'static str; 3],
    pub night: &'static str,
    pub intro: &'static str,
}

// Role bytes naming each movie slot in the background-movies section.
const ROLE_DAY_0: u8 = 0;
const ROLE_DAY_1: u8 = 1;
const ROLE_DAY_2: u8 = 2;
const ROLE_NIGHT: u8 = 3;
const ROLE_INTRO: u8 = 4;
const ROLE_COUNT: usize = 5;

/// Encodes the section: a count, then (role, length, name) entries in role
/// order.
pub fn encode_background_movies(movies: &BackgroundMovieNames) -> Vec<u8> {
    let entries = [
        (ROLE_DAY_0, movies.day[0]),
        (ROLE_DAY_1, movies.day[1]),
        (ROLE_DAY_2, movies.day[2]),
        (ROLE_NIGHT, movies.night),
        (ROLE_INTRO, movies.intro),
    ];
    let mut out = Vec::with_capacity(1 + entries.len() * 16);
    out.push(entries.len() as u8);
    for (role, name) in entries {
        let bytes = name.as_bytes();
        out.push(role);
        out.push(bytes.len() as u8);
        out.extend_from_slice(bytes);
    }
    out
}

/// Where a sprite overlay attaches: a sprite index plus an anchor rect
/// relative to the scene origin.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SpriteOverlayAnchor {
    pub sprite: u16,
    pub dx: i32,
    pub dy: i32,
    pub w: i32,
    pub h: i32,
}

/// Encodes the [`PARAM_SPRITE_OVERLAY_ANCHORS`] payload: a count byte,
/// then per overlay id a sprite index and a scene-relative rect
/// (`sprite u16, dx, dy, w, h i32`).
pub fn encode_sprite_overlay_anchors(anchors: &[SpriteOverlayAnchor]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + anchors.len() * 18);
    out.push(anchors.len() as u8);
    for anchor in anchors {
        out.extend_from_slice(&anchor.sprite.to_le_bytes());
        for value in [anchor.dx, anchor.dy, anchor.w, anchor.h] {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out
}

/// Decodes the [`PARAM_SPRITE_OVERLAY_ANCHORS`] payload: at most four
/// entries; a length mismatch or non-positive rect is invalid.
pub fn decode_sprite_overlay_anchors(payload: &[u8]) -> Result<Vec<SpriteOverlayAnchor>, Error> {
    let count = *payload.first().ok_or(Error::InvalidTables)? as usize;
    if count > 4 {
        return Err(Error::InvalidTables);
    }
    if payload.len() != 1 + count * 18 {
        return Err(Error::InvalidTables);
    }
    let mut anchors = Vec::with_capacity(count);
    for chunk in payload[1..].chunks_exact(18) {
        let word = |at: usize| {
            i32::from_le_bytes([chunk[at], chunk[at + 1], chunk[at + 2], chunk[at + 3]])
        };
        let anchor = SpriteOverlayAnchor {
            sprite: u16::from_le_bytes([chunk[0], chunk[1]]),
            dx: word(2),
            dy: word(6),
            w: word(10),
            h: word(14),
        };
        if anchor.w <= 0 || anchor.h <= 0 {
            return Err(Error::InvalidTables);
        }
        anchors.push(anchor);
    }
    Ok(anchors)
}

/// Frame tracks per wave kind: each row lists the shared-frame indexes
/// a wave cycles through; the last entry (-1) ends the track. Rows are
/// stored in reverse kind order (row 0 is kind 3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WaveFrameTracks {
    pub rows: [[i8; 8]; 3],
}

impl WaveFrameTracks {
    /// Track for a wave kind (1..=3), if any.
    pub fn for_type(&self, kind: u8) -> Option<&[i8; 8]> {
        let index = match kind {
            1 => 2,
            2 => 1,
            3 => 0,
            _ => return None,
        };
        self.rows.get(index)
    }
}

/// Encodes the tracks as three rows of eight signed bytes.
pub fn encode_wave_tracks(tracks: &WaveFrameTracks) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    for row in &tracks.rows {
        for &frame in row {
            out.push(frame as u8);
        }
    }
    out
}

/// Engine-convention asset names (the `FILR` section): fixed slots in
/// order — session palette, intro scene, wipe-objects bitmap, shared
/// backdrop, day overlay, sprite-overlay sprites, clouds. An absent slot carries no name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileNames {
    pub palette: Option<String>,
    pub intro: Option<String>,
    pub walk_objects: Option<String>,
    pub shared: Option<String>,
    pub day_overlay: Option<String>,
    pub sprite_overlay: Option<String>,
    pub clouds: Option<String>,
}

const FILE_NAME_SLOTS: usize = 7;

/// Decodes the file-names section: seven length-prefixed names in slot
/// order, a zero length marking an absent slot.
pub fn parse_file_names(section: &[u8]) -> Result<FileNames, Error> {
    let mut names: [Option<String>; FILE_NAME_SLOTS] = core::array::from_fn(|_| None);
    let mut cursor = 0usize;
    for name in names.iter_mut() {
        let len = *section.get(cursor).ok_or(Error::InvalidTables)? as usize;
        cursor += 1;
        let end = cursor.checked_add(len).ok_or(Error::InvalidTables)?;
        let bytes = section.get(cursor..end).ok_or(Error::InvalidTables)?;
        if !bytes.is_empty() {
            let text = core::str::from_utf8(bytes).map_err(|_| Error::InvalidTables)?;
            *name = Some(String::from(text));
        }
        cursor = end;
    }
    if cursor != section.len() {
        return Err(Error::InvalidTables);
    }
    Ok(FileNames {
        palette: names[0].take(),
        intro: names[1].take(),
        walk_objects: names[2].take(),
        shared: names[3].take(),
        day_overlay: names[4].take(),
        sprite_overlay: names[5].take(),
        clouds: names[6].take(),
    })
}

/// Encodes the file-names section: seven length-prefixed names in slot
/// order, a zero length marking an absent slot. An empty or longer-than-255
/// byte name is [`Error::InvalidName`] rather than an ambiguous/truncated
/// slot.
pub fn encode_file_names(names: &FileNames) -> Result<Vec<u8>, Error> {
    let slots = [
        &names.palette,
        &names.intro,
        &names.walk_objects,
        &names.shared,
        &names.day_overlay,
        &names.sprite_overlay,
        &names.clouds,
    ];
    let mut out = Vec::new();
    for slot in slots {
        match slot {
            Some(name) => {
                if name.is_empty() {
                    return Err(Error::InvalidName);
                }
                let bytes = name.as_bytes();
                let len = u8::try_from(bytes.len()).map_err(|_| Error::InvalidName)?;
                out.push(len);
                out.extend_from_slice(bytes);
            }
            None => out.push(0),
        }
    }
    Ok(out)
}

/// Encodes the sting section: the single sound id the runtime plays when
/// a special record starts (0 disables the sting).
pub fn encode_sting_sound(id: u8) -> Vec<u8> {
    Vec::from([id])
}

/// Decodes the sting section: exactly one sound-id byte.
pub fn parse_sting_sound(section: &[u8]) -> Result<u8, Error> {
    match section {
        [id] => Ok(*id),
        _ => Err(Error::InvalidTables),
    }
}

/// A static prop: scene-relative placement plus shared-frame animation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PropDef {
    pub id: u8,
    pub dx: i32,
    pub dy: i32,
    pub w: i32,
    pub h: i32,
    pub frame_base: u16,
    pub counter: u8,
}

/// Scenery rect (scene-relative) that suppresses wave sprites fully
/// contained in it; also the island bounding gate for the detail pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaveZone {
    pub dx: i32,
    pub dy: i32,
    pub w: i32,
    pub h: i32,
}

/// Which effect modes a scenery op runs in (bit flags).
pub const SCENERY_MODE_LIGHT: u8 = 1;
pub const SCENERY_MODE_FULL: u8 = 2;
/// `variant` value meaning the op runs in every layout variant.
pub const SCENERY_VARIANT_ANY: u8 = 2;
/// Action: draw a shared-set frame at the gate origin, or refresh a prop.
pub const SCENERY_ACTION_DRAW: u8 = 0;
pub const SCENERY_ACTION_REFRESH: u8 = 1;
/// Gate: whole-rect overlap, or just the dirty rect's bottom edge line.
pub const SCENERY_GATE_FULL: u8 = 0;
pub const SCENERY_GATE_LINE: u8 = 1;
/// Flags: gate by the island bounding rect, or by the waterline.
pub const SCENERY_FLAG_BOUND: u8 = 1;
pub const SCENERY_FLAG_WATERLINE: u8 = 2;

/// One clipped scenery refresh op in the island detail pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneryOp {
    pub variant: u8,
    pub modes: u8,
    pub action: u8,
    pub id: u8,
    pub gate_kind: u8,
    pub flags: u8,
    pub dx: i32,
    pub dy: i32,
    pub w: i32,
    pub h: i32,
}

/// The island scenery refresh program: shared gates plus an ordered op
/// list. Ops run in list order; per-op `variant`/`modes`/`flags` filter
/// which ops apply to a given call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scenery {
    pub waterline: i32,
    pub bound: WaveZone,
    pub ops: Vec<SceneryOp>,
}

/// Encodes props as `variant_count`, then per variant a count and fixed
/// records (id, counter, frame_base, dx, dy, w, h).
pub fn encode_props(variants: &[&[PropDef]]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(variants.len() as u8);
    for props in variants {
        out.push(props.len() as u8);
        for prop in props.iter() {
            out.push(prop.id);
            out.push(prop.counter);
            out.extend_from_slice(&prop.frame_base.to_le_bytes());
            for value in [prop.dx, prop.dy, prop.w, prop.h] {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
    }
    out
}

/// Decodes the props section; trailing bytes or a truncated record are
/// an error.
pub fn parse_props(section: &[u8]) -> Result<Vec<Vec<PropDef>>, Error> {
    let mut cursor = 0usize;
    let variant_count = *section.get(cursor).ok_or(Error::InvalidTables)? as usize;
    cursor += 1;
    let mut variants = Vec::with_capacity(variant_count);
    for _ in 0..variant_count {
        let count = *section.get(cursor).ok_or(Error::InvalidTables)? as usize;
        cursor += 1;
        let mut props = Vec::with_capacity(count);
        for _ in 0..count {
            let end = cursor.checked_add(20).ok_or(Error::InvalidTables)?;
            let bytes = section.get(cursor..end).ok_or(Error::InvalidTables)?;
            props.push(PropDef {
                id: bytes[0],
                counter: bytes[1],
                frame_base: u16::from_le_bytes([bytes[2], bytes[3]]),
                dx: i32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                dy: i32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
                w: i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
                h: i32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            });
            cursor = end;
        }
        variants.push(props);
    }
    if cursor != section.len() {
        return Err(Error::InvalidTables);
    }
    Ok(variants)
}

/// Encodes wave zones as `variant_count`, then per variant a count and
/// four-word rects.
pub fn encode_wave_zones(variants: &[&[WaveZone]]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(variants.len() as u8);
    for zones in variants {
        out.push(zones.len() as u8);
        for zone in zones.iter() {
            for value in [zone.dx, zone.dy, zone.w, zone.h] {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
    }
    out
}

/// Decodes the wave-zone section.
pub fn parse_wave_zones(section: &[u8]) -> Result<Vec<Vec<WaveZone>>, Error> {
    let mut cursor = 0usize;
    let variant_count = *section.get(cursor).ok_or(Error::InvalidTables)? as usize;
    cursor += 1;
    let mut variants = Vec::with_capacity(variant_count);
    for _ in 0..variant_count {
        let count = *section.get(cursor).ok_or(Error::InvalidTables)? as usize;
        cursor += 1;
        let mut zones = Vec::with_capacity(count);
        for _ in 0..count {
            let end = cursor.checked_add(16).ok_or(Error::InvalidTables)?;
            let bytes = section.get(cursor..end).ok_or(Error::InvalidTables)?;
            zones.push(WaveZone {
                dx: i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                dy: i32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                w: i32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
                h: i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            });
            cursor = end;
        }
        variants.push(zones);
    }
    if cursor != section.len() {
        return Err(Error::InvalidTables);
    }
    Ok(variants)
}

/// Encodes the scenery program: waterline, island bound, op count, then
/// each op as six flag bytes and a four-word gate rect.
pub fn encode_scenery(scenery: &Scenery) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&scenery.waterline.to_le_bytes());
    for value in [
        scenery.bound.dx,
        scenery.bound.dy,
        scenery.bound.w,
        scenery.bound.h,
    ] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.push(scenery.ops.len() as u8);
    for op in &scenery.ops {
        out.extend_from_slice(&[
            op.variant,
            op.modes,
            op.action,
            op.id,
            op.gate_kind,
            op.flags,
        ]);
        for value in [op.dx, op.dy, op.w, op.h] {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out
}

/// Decodes the scenery section.
pub fn parse_scenery(section: &[u8]) -> Result<Scenery, Error> {
    fn take_i32(section: &[u8], cursor: &mut usize) -> Result<i32, Error> {
        let end = cursor.checked_add(4).ok_or(Error::InvalidTables)?;
        let bytes = section.get(*cursor..end).ok_or(Error::InvalidTables)?;
        *cursor = end;
        Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    let mut cursor = 0usize;
    let waterline = take_i32(section, &mut cursor)?;
    let bound = WaveZone {
        dx: take_i32(section, &mut cursor)?,
        dy: take_i32(section, &mut cursor)?,
        w: take_i32(section, &mut cursor)?,
        h: take_i32(section, &mut cursor)?,
    };
    let op_count = *section.get(cursor).ok_or(Error::InvalidTables)? as usize;
    cursor += 1;
    let mut ops = Vec::with_capacity(op_count);
    for _ in 0..op_count {
        let header_end = cursor.checked_add(6).ok_or(Error::InvalidTables)?;
        let header = section.get(cursor..header_end).ok_or(Error::InvalidTables)?;
        cursor = header_end;
        let dx = take_i32(section, &mut cursor)?;
        let dy = take_i32(section, &mut cursor)?;
        let w = take_i32(section, &mut cursor)?;
        let h = take_i32(section, &mut cursor)?;
        if header[0] > SCENERY_VARIANT_ANY
            || header[1] == 0
            || header[1] & !(SCENERY_MODE_LIGHT | SCENERY_MODE_FULL) != 0
            || header[2] > SCENERY_ACTION_REFRESH
            || header[4] > SCENERY_GATE_LINE
            || header[5] & !(SCENERY_FLAG_BOUND | SCENERY_FLAG_WATERLINE) != 0
        {
            return Err(Error::InvalidTables);
        }
        ops.push(SceneryOp {
            variant: header[0],
            modes: header[1],
            action: header[2],
            id: header[3],
            gate_kind: header[4],
            flags: header[5],
            dx,
            dy,
            w,
            h,
        });
    }
    if cursor != section.len() {
        return Err(Error::InvalidTables);
    }
    Ok(Scenery {
        waterline,
        bound,
        ops,
    })
}

/// A random spawn region: base top-left plus x/y jitter range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpawnRegion {
    pub base_x: i32,
    pub base_y: i32,
    pub jitter_x: i32,
    pub jitter_y: i32,
}

/// Drifter spawn mechanics: pre-spawn region, per-tick parameters, the
/// off-screen edge offset, and the shared-frame ids of the drifter kinds.
/// The per-tick x base follows the wind using `edge`, so `pass.base_x` is
/// unused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrifterSpawn {
    pub init: SpawnRegion,
    pub pass: SpawnRegion,
    pub edge: i32,
    /// Shared-frame index per drifter kind.
    pub frames: [u16; 3],
}

/// Spawn mechanics: wave spawn regions (engine constants) plus, when the
/// shared bitmap's frame structure resolves, the drifter spawn data.
/// Generated at init; never wire-decoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnLayout {
    /// Big-wave (type 0) spawn region.
    pub wave_type0: SpawnRegion,
    /// The two scenery rects the big-wave spawn avoids; they mirror the
    /// trunk and boat draws in the scenery program, so a pack that moves
    /// those draws should move these anchors to match.
    pub wave_type0_anchors: [WaveZone; 2],
    /// Spawn regions for wave kinds 1..=3.
    pub wave_kinds: [SpawnRegion; 3],
    /// Drifter mechanics; absent when the frame structure does not
    /// resolve, which turns drifters off without affecting waves.
    pub drifter: Option<DrifterSpawn>,
}

/// Encodes engine-convention parameters: a count byte, then one
/// `(key u16, length u16, payload)` record per parameter. Counts beyond
/// u8 and payload lengths beyond u16 wrap on encode and fail on reload;
/// shipped and edited packs stay well within both.
pub fn encode_params(params: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(params.len() as u8);
    for &(key, payload) in params {
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// Decodes the parameter section. Duplicate keys, truncated records, and
/// trailing bytes are invalid.
pub fn parse_params(section: &[u8]) -> Result<Vec<(u16, Vec<u8>)>, Error> {
    let count = *section.first().ok_or(Error::InvalidTables)? as usize;
    let mut cursor = 1usize;
    let mut params: Vec<(u16, Vec<u8>)> = Vec::with_capacity(count);
    for _ in 0..count {
        let header_end = cursor.checked_add(4).ok_or(Error::InvalidTables)?;
        let header = section.get(cursor..header_end).ok_or(Error::InvalidTables)?;
        let key = u16::from_le_bytes([header[0], header[1]]);
        let len = u16::from_le_bytes([header[2], header[3]]) as usize;
        let payload_end = header_end.checked_add(len).ok_or(Error::InvalidTables)?;
        let payload = section
            .get(header_end..payload_end)
            .ok_or(Error::InvalidTables)?;
        if params.iter().any(|(existing, _)| *existing == key) {
            return Err(Error::InvalidTables);
        }
        params.push((key, payload.to_vec()));
        cursor = payload_end;
    }
    if cursor != section.len() {
        return Err(Error::InvalidTables);
    }
    Ok(params)
}

/// Encodes the [`PARAM_DAY_OVERLAY_ANCHORS`] payload.
pub fn encode_day_overlay_anchors(anchors: &[(i32, i32); 2]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    for &(dx, dy) in anchors {
        out.extend_from_slice(&dx.to_le_bytes());
        out.extend_from_slice(&dy.to_le_bytes());
    }
    out
}

/// Decodes the [`PARAM_DAY_OVERLAY_ANCHORS`] payload: exactly one
/// `(dx, dy)` pair per layout variant.
pub fn decode_day_overlay_anchors(payload: &[u8]) -> Result<[(i32, i32); 2], Error> {
    if payload.len() != 16 {
        return Err(Error::InvalidTables);
    }
    let word = |at: usize| {
        i32::from_le_bytes([payload[at], payload[at + 1], payload[at + 2], payload[at + 3]])
    };
    Ok([(word(0), word(4)), (word(8), word(12))])
}

/// Ambient content tables decoded from the resource pack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AmbientTables {
    pub wave_tracks: WaveFrameTracks,
    pub spawn: SpawnLayout,
    /// Engine-convention parameters `(key, payload)`; unknown keys are
    /// ignored by the runtime, and a known key's payload must be valid.
    pub params: Vec<(u16, Vec<u8>)>,
    /// Props per layout variant; a pack with a single variant reuses its
    /// first entry for every layout.
    pub props: Vec<Vec<PropDef>>,
    /// Wave-suppression zones per layout variant (same single-variant
    /// fallback as props).
    pub wave_zones: Vec<Vec<WaveZone>>,
    pub scenery: Option<Scenery>,
}

/// Decodes the movie-roles section: a count, then (role, length, name)
/// entries covering the three day variants, night, and intro.
pub fn parse_background_movies(section: &[u8]) -> Result<BackgroundMovies, Error> {
    let count = *section.first().ok_or(Error::InvalidTables)? as usize;
    let mut cursor = 1usize;
    let mut day: [Option<String>; 3] = [None, None, None];
    let mut night: Option<String> = None;
    let mut intro: Option<String> = None;
    let mut seen = [false; ROLE_COUNT];
    for _ in 0..count {
        let role = *section.get(cursor).ok_or(Error::InvalidTables)?;
        let len = *section.get(cursor + 1).ok_or(Error::InvalidTables)? as usize;
        if len == 0 || role as usize >= seen.len() || seen[role as usize] {
            return Err(Error::InvalidTables);
        }
        let start = cursor.checked_add(2).ok_or(Error::InvalidTables)?;
        let end = start.checked_add(len).ok_or(Error::InvalidTables)?;
        let bytes = section.get(start..end).ok_or(Error::InvalidTables)?;
        if core::str::from_utf8(bytes).is_err() {
            return Err(Error::InvalidTables);
        }
        let name = String::from(core::str::from_utf8(bytes).map_err(|_| Error::InvalidTables)?);
        seen[role as usize] = true;
        match role {
            ROLE_DAY_0 => day[0] = Some(name),
            ROLE_DAY_1 => day[1] = Some(name),
            ROLE_DAY_2 => day[2] = Some(name),
            ROLE_NIGHT => night = Some(name),
            ROLE_INTRO => intro = Some(name),
            _ => return Err(Error::InvalidTables),
        }
        cursor = end;
    }
    if cursor != section.len() || !seen.iter().all(|&present| present) {
        return Err(Error::InvalidTables);
    }
    let day = [
        day[0].take().ok_or(Error::InvalidTables)?,
        day[1].take().ok_or(Error::InvalidTables)?,
        day[2].take().ok_or(Error::InvalidTables)?,
    ];
    Ok(BackgroundMovies {
        day,
        night: night.ok_or(Error::InvalidTables)?,
        intro: intro.ok_or(Error::InvalidTables)?,
    })
}

fn parse_wave_tracks(section: &[u8]) -> Result<WaveFrameTracks, Error> {
    if section.len() != 3 * 8 {
        return Err(Error::InvalidTables);
    }
    let mut rows = [[0i8; 8]; 3];
    for (row_index, chunk) in section.chunks_exact(8).enumerate() {
        for (index, &byte) in chunk.iter().enumerate() {
            rows[row_index][index] = byte as i8;
        }
        let row = &rows[row_index];
        if row[7] != -1 || row[..7].iter().any(|&value| value < 0) {
            return Err(Error::InvalidTables);
        }
    }
    Ok(WaveFrameTracks { rows })
}

/// Row values substituted for generatable ambient sections a blob omits.
/// An explicit section always wins over a provided default.
#[derive(Clone, Debug, Default)]
pub struct AmbientDefaults {
    pub wave_tracks: Option<WaveFrameTracks>,
    pub props: Option<Vec<Vec<PropDef>>>,
    pub wave_zones: Option<Vec<Vec<WaveZone>>>,
    /// Spawn mechanics (zeroed regions when the loader provides none).
    pub spawn: SpawnLayout,
}

impl AmbientTables {
    /// Decodes the parameter and generatable sections: absent
    /// parameters are fine, a malformed present section or
    /// known-parameter payload is `InvalidTables`, and `defaults`
    /// substitute for any section the blob omits. A missing wave-track
    /// default is an error; props and zones fall back to feature-off when
    /// neither the blob nor the defaults supply them. Spawn has no wire
    /// section: it always comes from `defaults`.
    pub fn from_tables(tables: &Tables, defaults: AmbientDefaults) -> Result<Self, Error> {
        let wave_tracks = match tables.section(TAG_WAVE_FRAME_TRACKS) {
            Some(section) => parse_wave_tracks(section)?,
            None => defaults.wave_tracks.ok_or(Error::InvalidTables)?,
        };
        let props = match tables.section(TAG_PROPS) {
            Some(section) => parse_props(section)?,
            None => defaults.props.unwrap_or_default(),
        };
        let wave_zones = match tables.section(TAG_WAVE_ZONES) {
            Some(section) => parse_wave_zones(section)?,
            None => defaults.wave_zones.unwrap_or_default(),
        };
        let scenery = match tables.section(TAG_SCENERY) {
            Some(section) => Some(parse_scenery(section)?),
            None => None,
        };
        let params = match tables.section(TAG_PARAM) {
            Some(section) => parse_params(section)?,
            None => Vec::new(),
        };
        // Known engine-convention parameters must carry their documented
        // payload; unknown keys are kept for forward compatibility.
        for (key, payload) in &params {
            if *key == PARAM_DAY_OVERLAY_ANCHORS {
                decode_day_overlay_anchors(payload)?;
            }
            if *key == PARAM_SPRITE_OVERLAY_ANCHORS {
                decode_sprite_overlay_anchors(payload)?;
            }
        }
        let spawn = defaults.spawn;
        Ok(Self {
            wave_tracks,
            spawn,
            params,
            props,
            wave_zones,
            scenery,
        })
    }
}

/// One decoded registry row: gag type id and its asset name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GagTypeRow {
    pub id: u16,
    pub name: Vec<u8>,
}

/// Decodes the registry section: a count, then 15-byte entries (id +
/// NUL-padded name).
pub fn parse_gag_registry(section: &[u8]) -> Result<Vec<GagTypeRow>, Error> {
    if section.len() < 2 {
        return Err(Error::InvalidTables);
    }
    let count = u16::from_le_bytes([section[0], section[1]]) as usize;
    if section.len() != 2 + count * 15 {
        return Err(Error::InvalidTables);
    }
    let mut rows = Vec::with_capacity(count);
    for index in 0..count {
        let base = 2 + index * 15;
        let id = u16::from_le_bytes([section[base], section[base + 1]]);
        let raw_name = &section[base + 2..base + 15];
        let end = raw_name.iter().position(|&byte| byte == 0).unwrap_or(13);
        rows.push(GagTypeRow {
            id,
            name: raw_name[..end].to_vec(),
        });
    }
    Ok(rows)
}

/// Encodes the registry section: a count, then 15-byte entries (id +
/// NUL-padded name).
pub fn encode_gag_registry(rows: &[GagTypeRow]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + rows.len() * 15);
    out.extend_from_slice(&(rows.len() as u16).to_le_bytes());
    for row in rows {
        out.extend_from_slice(&row.id.to_le_bytes());
        let end = row.name.len().min(13);
        out.extend_from_slice(&row.name[..end]);
        for _ in end..13 {
            out.push(0);
        }
    }
    out
}

/// Encodes the default palette section: 16 RGB triplets.
pub fn encode_default_palette(palette: &[[u8; 3]; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 * 3);
    for color in palette {
        out.extend_from_slice(color);
    }
    out
}

/// Encodes the gray ramp section: 64 shade bytes.
pub fn encode_gray_ramp(ramp: &[u8; 64]) -> Vec<u8> {
    ramp.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn blob(sections: &[([u8; 4], &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(sections.len() as u16).to_le_bytes());
        for (tag, data) in sections {
            out.extend_from_slice(tag);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn parses_unknown_sections_and_round_trips_canonically() {
        let bytes = blob(&[(*b"ZZZZ", &[9]), (TAG_DEFAULT_PALETTE, &[1, 2, 3])]);
        let tables = Tables::parse(&bytes).unwrap();
        assert_eq!(tables.section(TAG_DEFAULT_PALETTE), Some(&[1, 2, 3][..]));
        assert_eq!(tables.section(*b"ZZZZ"), Some(&[9][..]));
        assert_eq!(tables.section(*b"NONE"), None);
        let encoded = tables.encode();
        assert_eq!(encoded[8..12], *b"DPAL");
        assert_eq!(encoded[19..23], *b"ZZZZ");
        let reparsed = Tables::parse(&encoded).unwrap();
        assert_eq!(reparsed.encode(), encoded);
        assert_eq!(reparsed.section(TAG_DEFAULT_PALETTE), Some(&[1, 2, 3][..]));
        assert_eq!(reparsed.section(*b"ZZZZ"), Some(&[9][..]));
    }

    #[test]
    fn parses_zero_section_header_and_round_trips() {
        let bytes = blob(&[]);
        let tables = Tables::parse(&bytes).unwrap();
        assert!(tables.is_empty());
        assert_eq!(tables.encode(), bytes);
    }

    #[test]
    fn rejects_truncated_section_header() {
        let mut bytes = blob(&[]);
        bytes[6] = 1;
        assert_eq!(Tables::parse(&bytes), Err(Error::InvalidTables));
    }

    #[test]
    fn rejects_count_larger_than_the_blob_can_hold() {
        let mut bytes = blob(&[]);
        bytes[6] = 0xff;
        bytes[7] = 0xff;
        assert_eq!(Tables::parse(&bytes), Err(Error::InvalidTables));
    }

    #[test]
    fn rejects_malformed_blobs() {
        assert_eq!(Tables::parse(b"ATBL"), Err(Error::InvalidTables));
        let mut bad_magic = blob(&[]);
        bad_magic[0] = b'X';
        assert_eq!(Tables::parse(&bad_magic), Err(Error::InvalidTables));
        let mut bad_version = blob(&[]);
        bad_version[4] = 2;
        assert_eq!(Tables::parse(&bad_version), Err(Error::InvalidTables));
        assert_eq!(
            Tables::parse(&blob(&[
                (TAG_DEFAULT_PALETTE, &[1]),
                (TAG_DEFAULT_PALETTE, &[2])
            ])),
            Err(Error::InvalidTables)
        );
        let mut trailing = blob(&[(TAG_DEFAULT_PALETTE, &[1])]);
        trailing.push(0);
        assert_eq!(Tables::parse(&trailing), Err(Error::InvalidTables));
        let mut truncated = blob(&[(TAG_DEFAULT_PALETTE, &[1, 2])]);
        truncated.pop();
        assert_eq!(Tables::parse(&truncated), Err(Error::InvalidTables));
    }

    #[test]
    fn merge_replaces_sections_and_keeps_the_rest() {
        let mut base = Tables::default();
        base.set_section(TAG_RECIPE_POOL, vec![1]);
        base.set_section(*b"OLDX", vec![9]);
        let mut overlay = Tables::default();
        overlay.set_section(TAG_RECIPE_POOL, vec![7, 8]);
        overlay.set_section(*b"ZZZZ", vec![3]);
        base.merge(&overlay);
        assert_eq!(base.section(TAG_RECIPE_POOL), Some(&[7, 8][..]));
        assert_eq!(base.section(*b"OLDX"), Some(&[9][..]));
        assert_eq!(base.section(*b"ZZZZ"), Some(&[3][..]));
        assert_eq!(base.len(), 3);
    }

    #[test]
    fn set_section_replaces_in_place() {
        let mut tables = Tables::default();
        tables.set_section(*b"TEST", vec![1, 2]);
        tables.set_section(*b"TEST", vec![3]);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables.section(*b"TEST"), Some(&[3][..]));
    }

    #[test]
    fn sprite_overlay_anchor_payloads_round_trip_and_reject_malformed() {
        let anchors = [
            SpriteOverlayAnchor { sprite: 0, dx: 0x19B, dy: 0x12A, w: 40, h: 34 },
            SpriteOverlayAnchor { sprite: 2, dx: 0x195, dy: 0x10B, w: 56, h: 65 },
        ];
        let encoded = encode_sprite_overlay_anchors(&anchors);
        assert_eq!(decode_sprite_overlay_anchors(&encoded), Ok(anchors.to_vec()));
        assert_eq!(decode_sprite_overlay_anchors(&[]), Err(Error::InvalidTables));
        assert_eq!(decode_sprite_overlay_anchors(&[5]), Err(Error::InvalidTables));
        assert_eq!(
            decode_sprite_overlay_anchors(&encoded[..encoded.len() - 1]),
            Err(Error::InvalidTables)
        );
        let mut zero_width = encoded.clone();
        zero_width[11] = 0;
        zero_width[12] = 0;
        zero_width[13] = 0;
        zero_width[14] = 0;
        assert_eq!(decode_sprite_overlay_anchors(&zero_width), Err(Error::InvalidTables));
    }

    #[test]
    fn file_names_round_trip_and_reject_malformed_sections() {
        let names = FileNames {
            palette: Some(String::from("P.PAL")),
            intro: None,
            walk_objects: Some(String::from("W.BMP")),
            shared: Some(String::from("S.BMP")),
            day_overlay: None,
            sprite_overlay: Some(String::from("H.BMP")),
            clouds: None,
        };
        let bytes = encode_file_names(&names).unwrap();
        assert_eq!(parse_file_names(&bytes), Ok(names));
        assert_eq!(
            parse_file_names(&bytes[..bytes.len() - 1]),
            Err(Error::InvalidTables)
        );
        assert_eq!(
            parse_file_names(&[1, 0xFF, 0, 0, 0, 0, 0, 0]),
            Err(Error::InvalidTables)
        );
        let overlong = FileNames {
            palette: Some(String::from("x").repeat(256)),
            ..FileNames::default()
        };
        assert_eq!(encode_file_names(&overlong), Err(Error::InvalidName));
        let empty = FileNames {
            intro: Some(String::new()),
            ..FileNames::default()
        };
        assert_eq!(encode_file_names(&empty), Err(Error::InvalidName));
    }

    #[test]
    fn props_zones_and_scenery_round_trip_and_reject_malformed_sections() {
        let v0 = [
            PropDef { id: 3, dx: 0x10F, dy: 0x132, w: 0x48, h: 0x1D, frame_base: 3, counter: 0 },
            PropDef { id: 6, dx: -4, dy: 0x13F, w: 0x9C, h: 0x19, frame_base: 6, counter: 1 },
        ];
        let v1 = [
            PropDef { id: 0x1E, dx: 0xEA, dy: 0x143, w: 0x78, h: 0x30, frame_base: 30, counter: 0 },
        ];
        let encoded = encode_props(&[&v0, &v1]);
        assert_eq!(parse_props(&encoded), Ok(vec![v0.to_vec(), v1.to_vec()]));
        assert_eq!(parse_props(&encoded[..encoded.len() - 1]), Err(Error::InvalidTables));
        assert_eq!(parse_props(&[2, 2, 1]), Err(Error::InvalidTables));

        let zones = [WaveZone { dx: 1, dy: 2, w: 3, h: 4 }, WaveZone { dx: -1, dy: -2, w: 5, h: 6 }];
        let encoded = encode_wave_zones(&[&zones, &zones[..1]]);
        assert_eq!(parse_wave_zones(&encoded), Ok(vec![zones.to_vec(), zones[..1].to_vec()]));
        assert_eq!(parse_wave_zones(&[1, 2, 0]), Err(Error::InvalidTables));

        let scenery = Scenery {
            waterline: 0x125,
            bound: WaveZone { dx: 0, dy: 0xD6, w: 0x280, h: 0x10A },
            ops: vec![
                SceneryOp {
                    variant: SCENERY_VARIANT_ANY,
                    modes: SCENERY_MODE_LIGHT,
                    action: SCENERY_ACTION_DRAW,
                    id: 0x0D,
                    gate_kind: SCENERY_GATE_FULL,
                    flags: SCENERY_FLAG_WATERLINE,
                    dx: 0x1BB, dy: 0x94, w: 0x16, h: 0x91,
                },
                SceneryOp {
                    variant: 1,
                    modes: SCENERY_MODE_FULL,
                    action: SCENERY_ACTION_REFRESH,
                    id: 0x1E,
                    gate_kind: SCENERY_GATE_LINE,
                    flags: SCENERY_FLAG_BOUND,
                    dx: 0xEA, dy: 0x143, w: 0x78, h: 0x30,
                },
            ],
        };
        let encoded = encode_scenery(&scenery);
        assert_eq!(parse_scenery(&encoded), Ok(scenery.clone()));
        assert_eq!(parse_scenery(&encoded[..encoded.len() - 1]), Err(Error::InvalidTables));
        assert_eq!(parse_scenery(&encoded[..20]), Err(Error::InvalidTables));
        let mut bad_action = encoded.clone();
        bad_action[23] = 9;
        assert_eq!(parse_scenery(&bad_action), Err(Error::InvalidTables));
        let mut no_mode = encoded.clone();
        no_mode[22] = 0;
        assert_eq!(parse_scenery(&no_mode), Err(Error::InvalidTables));
        let mut bad_variant = encoded.clone();
        bad_variant[21] = 3;
        assert_eq!(parse_scenery(&bad_variant), Err(Error::InvalidTables));
    }

    #[test]
    fn params_round_trip_and_reject_malformed_sections() {
        let payload = encode_day_overlay_anchors(&[(0x201, 0x10A), (0x212, 0x119)]);
        let encoded = encode_params(&[
            (PARAM_DAY_OVERLAY_ANCHORS, payload.as_slice()),
            (7, &[1, 2][..]),
        ]);
        assert_eq!(
            parse_params(&encoded),
            Ok(vec![(PARAM_DAY_OVERLAY_ANCHORS, payload.clone()), (7, vec![1, 2])])
        );
        let duplicate = encode_params(&[(1, &[0][..]), (1, &[0][..])]);
        assert_eq!(parse_params(&duplicate), Err(Error::InvalidTables));
        assert_eq!(
            parse_params(&encoded[..encoded.len() - 1]),
            Err(Error::InvalidTables)
        );
        let mut trailing = encoded.clone();
        trailing.push(9);
        assert_eq!(parse_params(&trailing), Err(Error::InvalidTables));
        assert_eq!(
            decode_day_overlay_anchors(&payload),
            Ok([(0x201, 0x10A), (0x212, 0x119)])
        );
        assert_eq!(
            decode_day_overlay_anchors(&[0; 4]),
            Err(Error::InvalidTables)
        );
    }

    #[test]
    fn sting_sound_round_trip_and_reject_malformed_sections() {
        assert_eq!(encode_sting_sound(0x19), vec![0x19]);
        assert_eq!(parse_sting_sound(&[0x19]), Ok(0x19));
        assert_eq!(parse_sting_sound(&[]), Err(Error::InvalidTables));
        assert_eq!(parse_sting_sound(&[1, 2]), Err(Error::InvalidTables));
    }
}
