//! The shipped default content tables for the built-in pack.
//!
//! This crate holds pack *data* — the typed default constants and the pinned
//! `ATBL` wire image they encode to through the shared
//! `antics-assets::tables` codecs (a test pins the two together). The blob
//! carries only the authored content: show design, wipe art,
//! sprite-overlay parameters, scenery program, day-overlay parameters,
//! and file names. Sections the
//! runtime generates at init (transition ranking, scene wipe ids, wave
//! tracks, props, wave zones, spawn mechanics) are not shipped here; the
//! palette and gray ramp come from the pack's `PAL` asset plus the engine
//! fallback, and the sting defaults to an engine constant. The `DEFAULT_*`
//! constants for generated values are kept as the parity oracles the
//! runtime tests compare generation against. The shell injects these
//! tables when an archive carries no `TABLES.ATBL` record, so a pristine
//! pack keeps running without any tables in the runtime.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use antics_assets::tables::{
    PropDef, Recipe, SceneWipeIds, SpawnRegion, SpriteOverlayAnchor, Tables, WaveFrameTracks, WipeEntry,
    WipeParam, SceneryOp, WaveZone, SCENE_COUNT, SCENERY_ACTION_DRAW, SCENERY_ACTION_REFRESH,
    SCENERY_FLAG_BOUND, SCENERY_FLAG_WATERLINE, SCENERY_GATE_FULL, SCENERY_GATE_LINE,
    SCENERY_MODE_FULL, SCENERY_MODE_LIGHT, SCENERY_VARIANT_ANY, WIPE_ID_COUNT,
};

#[cfg(test)]
use alloc::string::String;
#[cfg(test)]
use antics_assets::tables::{
    encode_day_overlay_anchors, encode_file_names, encode_option_lists, encode_params,
    encode_recipes, encode_scenery, encode_sprite_overlay_anchors, encode_wipe_params,
    encode_wipe_rows, FileNames, Scenery, PARAM_DAY_OVERLAY_ANCHORS,
    PARAM_SPRITE_OVERLAY_ANCHORS, TAG_DEFAULT_PALETTE, TAG_FILE_NAMES, TAG_GRAY_RAMP,
    TAG_OPTION_LISTS, TAG_PARAM, TAG_PROPS, TAG_RECIPE_POOL,
    TAG_SCENE_WIPE_IDS, TAG_SCENERY, TAG_STING_SOUND, TAG_TRANSITION_MATRIX, TAG_WAVE_FRAME_TRACKS,
    TAG_WAVE_ZONES, TAG_WIPE_PARAMS, TAG_WIPE_ROWS,
};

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

/// Shipped default sprite-overlay anchors for ids 1..=4, in id order
/// (the pack's seasonal holiday sprites).
pub const DEFAULT_SPRITE_OVERLAY_ANCHORS: [SpriteOverlayAnchor; 4] = [
    SpriteOverlayAnchor { sprite: 0x0000, dx: 0x019b, dy: 0x012a, w: 40, h: 34 },
    SpriteOverlayAnchor { sprite: 0x0002, dx: 0x0195, dy: 0x010b, w: 56, h: 65 },
    SpriteOverlayAnchor { sprite: 0x0003, dx: 0x016a, dy: 0x009b, w: 152, h: 47 },
    SpriteOverlayAnchor { sprite: 0x0001, dx: 0x014e, dy: 0x011e, w: 128, h: 48 },
];

/// Shipped default wave frame tracks: rows in reverse kind order (row 0 is
/// kind 3), each ending in the -1 retire marker.
pub const DEFAULT_WAVE_TRACKS: WaveFrameTracks = WaveFrameTracks {
    rows: [
        [26, 27, 28, 29, 28, 27, 26, -1],
        [22, 23, 24, 25, 24, 23, 22, -1],
        [18, 19, 20, 21, 20, 19, 18, -1],
    ],
};

/// Scene props per layout variant (id, rect, shared-frame base, counter).
pub const DEFAULT_PROPS: [&[PropDef]; 2] = [
    &[
        PropDef { id: 3, dx: 0x10F, dy: 0x132, w: 0x48, h: 0x1D, frame_base: 3, counter: 0 },
        PropDef { id: 6, dx: 0x16D, dy: 0x13F, w: 0x9C, h: 0x19, frame_base: 6, counter: 1 },
        PropDef { id: 9, dx: 0x207, dy: 0x12F, w: 0x41, h: 0x20, frame_base: 9, counter: 2 },
    ],
    &[
        PropDef { id: 0x1E, dx: 0xEA, dy: 0x143, w: 0x78, h: 0x30, frame_base: 30, counter: 0 },
        PropDef { id: 0x21, dx: 0x170, dy: 0x164, w: 0xAB, h: 0x1C, frame_base: 33, counter: 1 },
        PropDef { id: 0x24, dx: 0x22F, dy: 0x143, w: 0x51, h: 0x30, frame_base: 36, counter: 2 },
        PropDef { id: 0x27, dx: 0x82, dy: 0x154, w: 0x61, h: 0x1D, frame_base: 39, counter: 0 },
    ],
];

/// Wave-suppression zones per layout variant (scene-relative rects).
pub const DEFAULT_WAVE_ZONES: [&[WaveZone]; 2] = [
    &[
        WaveZone { dx: 0x10F, dy: 0x132, w: 0x48, h: 0x1D },
        WaveZone { dx: 0x16D, dy: 0x13F, w: 0x9C, h: 0x19 },
        WaveZone { dx: 0x207, dy: 0x12F, w: 0x41, h: 0x20 },
    ],
    &[
        WaveZone { dx: 0xEA, dy: 0x143, w: 0x78, h: 0x30 },
        WaveZone { dx: 0x170, dy: 0x164, w: 0xAB, h: 0x1C },
        WaveZone { dx: 0x22F, dy: 0x143, w: 0x51, h: 0x30 },
    ],
];

/// Island waterline the light-mode trunk refresh is gated against.
pub const DEFAULT_WATERLINE: i32 = 0x125;
/// Bounding rect that gates the variant-specific scenery refresh ops.
pub const DEFAULT_SCENERY_BOUND: WaveZone = WaveZone { dx: 0, dy: 0xD6, w: 0x280, h: 0x10A };

/// Ordered detail-pass refresh ops: (variant, modes, action, id, gate,
/// flags, dx, dy, w, h). Ops run in list order; per-op variant and mode
/// filter which apply to a call.
pub const DEFAULT_SCENERY_OPS: [SceneryOp; 14] = [
    SceneryOp { variant: SCENERY_VARIANT_ANY, modes: SCENERY_MODE_LIGHT, action: SCENERY_ACTION_DRAW, id: 0x0D, gate_kind: SCENERY_GATE_FULL, flags: SCENERY_FLAG_WATERLINE, dx: 0x1BB, dy: 0x94, w: 0x16, h: 0x91 },
    SceneryOp { variant: 1, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_DRAW, id: 2, gate_kind: SCENERY_GATE_FULL, flags: SCENERY_FLAG_BOUND, dx: 0x97, dy: 0x148, w: 0x39, h: 0x1E },
    SceneryOp { variant: 1, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_REFRESH, id: 0x27, gate_kind: SCENERY_GATE_LINE, flags: SCENERY_FLAG_BOUND, dx: 0x82, dy: 0x154, w: 0x61, h: 0x1D },
    SceneryOp { variant: SCENERY_VARIANT_ANY, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_DRAW, id: 0, gate_kind: SCENERY_GATE_FULL, flags: SCENERY_FLAG_BOUND, dx: 0x121, dy: 0x117, w: 0x117, h: 0x33 },
    SceneryOp { variant: 1, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_DRAW, id: 1, gate_kind: SCENERY_GATE_FULL, flags: SCENERY_FLAG_BOUND, dx: 0xFA, dy: 0x12F, w: 0x17C, h: 0x45 },
    SceneryOp { variant: 1, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_REFRESH, id: 0x1E, gate_kind: SCENERY_GATE_LINE, flags: SCENERY_FLAG_BOUND, dx: 0xEA, dy: 0x143, w: 0x78, h: 0x30 },
    SceneryOp { variant: 1, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_REFRESH, id: 0x21, gate_kind: SCENERY_GATE_LINE, flags: SCENERY_FLAG_BOUND, dx: 0x170, dy: 0x164, w: 0xAB, h: 0x1C },
    SceneryOp { variant: 1, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_REFRESH, id: 0x24, gate_kind: SCENERY_GATE_LINE, flags: SCENERY_FLAG_BOUND, dx: 0x22F, dy: 0x143, w: 0x51, h: 0x30 },
    SceneryOp { variant: 0, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_REFRESH, id: 3, gate_kind: SCENERY_GATE_LINE, flags: SCENERY_FLAG_BOUND, dx: 0x10F, dy: 0x132, w: 0x48, h: 0x1D },
    SceneryOp { variant: 0, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_REFRESH, id: 6, gate_kind: SCENERY_GATE_LINE, flags: SCENERY_FLAG_BOUND, dx: 0x16D, dy: 0x13F, w: 0x9C, h: 0x19 },
    SceneryOp { variant: 0, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_REFRESH, id: 9, gate_kind: SCENERY_GATE_LINE, flags: SCENERY_FLAG_BOUND, dx: 0x207, dy: 0x12F, w: 0x41, h: 0x20 },
    SceneryOp { variant: SCENERY_VARIANT_ANY, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_DRAW, id: 0x0D, gate_kind: SCENERY_GATE_FULL, flags: 0, dx: 0x1BB, dy: 0x94, w: 0x16, h: 0x91 },
    SceneryOp { variant: SCENERY_VARIANT_ANY, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_DRAW, id: 0x0C, gate_kind: SCENERY_GATE_FULL, flags: 0, dx: 0x16E, dy: 0x7A, w: 0x94, h: 0x45 },
    SceneryOp { variant: SCENERY_VARIANT_ANY, modes: SCENERY_MODE_FULL, action: SCENERY_ACTION_DRAW, id: 0x0E, gate_kind: SCENERY_GATE_FULL, flags: 0, dx: 0x18D, dy: 0x117, w: 0x68, h: 0x26 },
];

/// Shipped pack's day-overlay anchors (its shore-foam band), one
/// `(dx, dy)` pair per layout variant.
pub const DEFAULT_DAY_OVERLAY_ANCHORS: [(i32, i32); 2] = [(0x201, 0x10A), (0x212, 0x119)];
/// Big-wave (type 0) spawn region and its two avoided scenery rects.
pub const DEFAULT_WAVE_TYPE0: SpawnRegion = SpawnRegion { base_x: 0, base_y: 0xD6, jitter_x: 0x280, jitter_y: 0x23 };
pub const DEFAULT_WAVE_TYPE0_ANCHORS: [WaveZone; 2] = [
    WaveZone { dx: 0x1BB, dy: 0x94, w: 0x16, h: 0x91 },
    WaveZone { dx: 0x16E, dy: 0x7A, w: 0x94, h: 0x45 },
];
/// Spawn regions for wave kinds 1..=3.
pub const DEFAULT_WAVE_KINDS: [SpawnRegion; 3] = [
    SpawnRegion { base_x: -10, base_y: 0xF9, jitter_x: 0x28A, jitter_y: 0x28 },
    SpawnRegion { base_x: -40, base_y: 0x121, jitter_x: 0x2A8, jitter_y: 0x5D },
    SpawnRegion { base_x: -70, base_y: 0x17E, jitter_x: 0x2C6, jitter_y: 0x8E },
];
/// Sky-drifter pre-spawn region, per-tick spawn parameters, and the
/// off-screen edge offset; `drifter_pass.base_x` is unused.
pub const DEFAULT_DRIFTER_INIT: SpawnRegion = SpawnRegion { base_x: 0, base_y: 1, jitter_x: 0x280, jitter_y: 0x8B };
pub const DEFAULT_DRIFTER_PASS: SpawnRegion = SpawnRegion { base_x: 0, base_y: 1, jitter_x: 1000, jitter_y: 0x8B };
pub const DEFAULT_DRIFTER_EDGE: i32 = 1000;
/// Shared-frame index per drifter kind.
pub const DEFAULT_DRIFTER_FRAMES: [u16; 3] = [0x0F, 0x10, 0x11];

/// The default pack's content tables: the pinned `ATBL` wire image, decoded.
/// It carries only the authored sections; the gag registry, backdrop movie
/// roles, and every generated section (see the crate docs) are filled in by
/// the runtime. The `DEFAULT_*` constants are the readable source of truth;
/// the tests prove they encode to this exact blob, so a stale pin fails the
/// suite, not the runtime.
pub fn tables() -> Tables {
    Tables::parse(include_bytes!("../testdata/default-tables.atbl")).unwrap_or_default()
}

#[cfg(test)]
fn tables_from_constants() -> Tables {
    let mut tables = Tables::default();
    tables.set_section(TAG_RECIPE_POOL, encode_recipes(&DEFAULT_RECIPES));
    tables.set_section(TAG_OPTION_LISTS, encode_option_lists(&DEFAULT_OPTION_LISTS));
    tables.set_section(TAG_WIPE_PARAMS, encode_wipe_params(&DEFAULT_WIPE_PARAMS));
    tables.set_section(TAG_WIPE_ROWS, encode_wipe_rows(&DEFAULT_WIPE_ROWS));
    let overlay_anchors = encode_day_overlay_anchors(&DEFAULT_DAY_OVERLAY_ANCHORS);
    let sprite_overlay_anchors =
        encode_sprite_overlay_anchors(&DEFAULT_SPRITE_OVERLAY_ANCHORS);
    tables.set_section(
        TAG_PARAM,
        encode_params(&[
            (PARAM_DAY_OVERLAY_ANCHORS, overlay_anchors.as_slice()),
            (PARAM_SPRITE_OVERLAY_ANCHORS, sprite_overlay_anchors.as_slice()),
        ]),
    );
    tables.set_section(
        TAG_SCENERY,
        encode_scenery(&Scenery {
            waterline: DEFAULT_WATERLINE,
            bound: DEFAULT_SCENERY_BOUND,
            ops: DEFAULT_SCENERY_OPS.to_vec(),
        }),
    );
    let names = FileNames {
        palette: Some(String::from("JOHNCAST.PAL")),
        intro: Some(String::from("INTRO.SCR")),
        walk_objects: Some(String::from("JOHNWALK.BMP")),
        shared: Some(String::from("BACKGRND.BMP")),
        day_overlay: Some(String::from("MRAFT.BMP")),
        sprite_overlay: Some(String::from("HOLIDAY.BMP")),
        clouds: Some(String::from("CLOUDS.BMP")),
    };
    tables.set_section(
        TAG_FILE_NAMES,
        encode_file_names(&names).expect("shipped names fit the u8 length prefix"),
    );
    tables
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_frozen_wire_image() {
        let expected: &[u8] = include_bytes!("../testdata/default-tables.atbl");
        let constants = tables_from_constants();
        assert_eq!(constants.encode().as_slice(), expected);
        assert_eq!(tables().encode().as_slice(), expected);
    }

    #[test]
    fn ships_only_the_authored_sections() {
        let tables = tables();
        assert_eq!(tables.section(TAG_RECIPE_POOL).unwrap().len(), 80 * 17);
        assert!(tables.section(TAG_OPTION_LISTS).unwrap().len() > 2);
        assert_eq!(tables.section(TAG_WIPE_PARAMS).unwrap().len(), 35 * 3);
        assert!(tables.section(TAG_WIPE_ROWS).unwrap().len() > 2);
        let params =
            antics_assets::tables::parse_params(tables.section(TAG_PARAM).unwrap()).unwrap();
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].0, PARAM_DAY_OVERLAY_ANCHORS);
        assert_eq!(params[0].1.len(), 16);
        assert_eq!(params[1].0, PARAM_SPRITE_OVERLAY_ANCHORS);
        assert_eq!(params[1].1.len(), 1 + 4 * 18);
        let scenery = antics_assets::tables::parse_scenery(tables.section(TAG_SCENERY).unwrap())
            .unwrap();
        assert_eq!(scenery.ops.len(), 14);
        let names =
            antics_assets::tables::parse_file_names(tables.section(TAG_FILE_NAMES).unwrap())
                .unwrap();
        assert_eq!(names.palette.as_deref(), Some("JOHNCAST.PAL"));
        assert_eq!(names.intro.as_deref(), Some("INTRO.SCR"));
        assert_eq!(names.walk_objects.as_deref(), Some("JOHNWALK.BMP"));
        assert_eq!(names.shared.as_deref(), Some("BACKGRND.BMP"));
        assert_eq!(names.day_overlay.as_deref(), Some("MRAFT.BMP"));
        assert_eq!(names.sprite_overlay.as_deref(), Some("HOLIDAY.BMP"));
        assert_eq!(names.clouds.as_deref(), Some("CLOUDS.BMP"));
        for tag in [
            antics_assets::tables::TAG_BACKGROUND_MOVIES,
            TAG_TRANSITION_MATRIX,
            TAG_SCENE_WIPE_IDS,
            TAG_WAVE_FRAME_TRACKS,
            TAG_DEFAULT_PALETTE,
            TAG_GRAY_RAMP,
            TAG_STING_SOUND,
            TAG_PROPS,
            TAG_WAVE_ZONES,
        ] {
            assert!(
                tables.section(tag).is_none(),
                "generated section must not ship in the blob"
            );
        }
    }
}
