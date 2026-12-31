//! Generation of engine-default section values from pack structure.
//!
//! Schedule and ambient sections whose values are engine-model behavior
//! or pure structure are generated at init instead of shipped: the two
//! defaults fns derive values for the sections a blob leaves out, and the
//! strict `from_tables` loaders substitute them while an explicit section
//! always wins. Structural derivations that cannot find their expected
//! shape fail for the once-required sections (transition, scene wipes,
//! wave tracks) and leave the optional ones unset (feature off).

use alloc::vec::Vec;

use antics_assets::tables::{
    AmbientDefaults, DrifterSpawn, PropDef, SpawnLayout, SpawnRegion, Tables, WaveFrameTracks,
    WaveZone, TAG_PROPS, TAG_WAVE_FRAME_TRACKS, TAG_WAVE_ZONES,
};

use crate::Error;

/// Prop count per layout variant and the placement rects
/// `(dx, dy, w, h)` per variant and position.
const PROP_VARIANT_COUNTS: [usize; 2] = [3, 4];
const PROP_RECTS: [[[i16; 4]; 4]; 2] = [
    [
        [0x10F, 0x132, 0x48, 0x1D],
        [0x16D, 0x13F, 0x9C, 0x19],
        [0x207, 0x12F, 0x41, 0x20],
        [0, 0, 0, 0],
    ],
    [
        [0xEA, 0x143, 0x78, 0x30],
        [0x170, 0x164, 0xAB, 0x1C],
        [0x22F, 0x143, 0x51, 0x30],
        [0x82, 0x154, 0x61, 0x1D],
    ],
];

/// Shared-frame ids the scene build draws as fixed scenery; the drifter
/// sprites are the only frames no other system claims.
const SCENERY_FRAME_IDS: [u8; 6] = [0, 1, 2, 0x0C, 0x0D, 0x0E];

const WAVE_TYPE0: SpawnRegion = SpawnRegion {
    base_x: 0,
    base_y: 0xD6,
    jitter_x: 0x280,
    jitter_y: 0x23,
};
const WAVE_TYPE0_ANCHORS: [WaveZone; 2] = [
    WaveZone {
        dx: 0x1BB,
        dy: 0x94,
        w: 0x16,
        h: 0x91,
    },
    WaveZone {
        dx: 0x16E,
        dy: 0x7A,
        w: 0x94,
        h: 0x45,
    },
];
const WAVE_KINDS: [SpawnRegion; 3] = [
    SpawnRegion {
        base_x: -10,
        base_y: 0xF9,
        jitter_x: 0x28A,
        jitter_y: 0x28,
    },
    SpawnRegion {
        base_x: -40,
        base_y: 0x121,
        jitter_x: 0x2A8,
        jitter_y: 0x5D,
    },
    SpawnRegion {
        base_x: -70,
        base_y: 0x17E,
        jitter_x: 0x2C6,
        jitter_y: 0x8E,
    },
];
const DRIFTER_INIT: SpawnRegion = SpawnRegion {
    base_x: 0,
    base_y: 1,
    jitter_x: 0x280,
    jitter_y: 0x8B,
};
const DRIFTER_PASS: SpawnRegion = SpawnRegion {
    base_x: 0,
    base_y: 1,
    jitter_x: 1000,
    jitter_y: 0x8B,
};
const DRIFTER_EDGE: i32 = 1000;

const MAX_RUNS: usize = 64;
const MAX_FRAMES: usize = 128;

/// Records maximal runs of consecutive frames sharing the comparison key
/// (full frame or height only) as (start, len) pairs.
fn scan_runs(
    dims: &[(u16, u16)],
    by_height: bool,
    out: &mut [(usize, usize); MAX_RUNS],
) -> usize {
    let mut count = 0usize;
    let mut start = 0usize;
    while start < dims.len() {
        let mut end = start + 1;
        while end < dims.len()
            && (if by_height {
                dims[end].1 == dims[start].1
            } else {
                dims[end] == dims[start]
            })
        {
            end += 1;
        }
        if count < MAX_RUNS {
            out[count] = (start, end - start);
            count += 1;
        }
        start = end;
    }
    count
}

/// Builds the three wave frame tracks from the frame runs: the three
/// four-frame groups of identical size ping-pong forward then back, one
/// group per wave kind (smallest first), retired by the -1 terminator.
fn wave_tracks(runs: &[(usize, usize)]) -> Option<WaveFrameTracks> {
    let mut groups = [0usize; 3];
    let mut found = 0usize;
    for &(start, len) in runs {
        if len == 4 {
            if found == 3 || start + 3 > 126 {
                return None;
            }
            groups[found] = start;
            found += 1;
        }
    }
    if found != 3 {
        return None;
    }
    let mut rows = [[-1i8; 8]; 3];
    for (kind, &base) in groups.iter().enumerate() {
        let first = base as i8;
        rows[2 - kind] = [
            first,
            first + 1,
            first + 2,
            first + 3,
            first + 2,
            first + 1,
            first,
            -1,
        ];
    }
    Some(WaveFrameTracks { rows })
}

/// Collects prop strips — consecutive three-frame runs of equal height —
/// zipped against the placement rects; a strip height that disagrees with
/// its rect rejects the derivation.
fn prop_variants(dims: &[(u16, u16)], runs: &[(usize, usize)]) -> Option<Vec<Vec<PropDef>>> {
    let mut strips = [0usize; 7];
    let mut found = 0usize;
    for &(start, len) in runs {
        if len == 3 {
            if found == 7 {
                return None;
            }
            strips[found] = start;
            found += 1;
        }
    }
    if found != 7 {
        return None;
    }
    let mut variants = Vec::with_capacity(PROP_VARIANT_COUNTS.len());
    let mut next = 0usize;
    for (variant, &count) in PROP_VARIANT_COUNTS.iter().enumerate() {
        let mut props = Vec::with_capacity(count);
        for index in 0..count {
            let base = strips[next + index];
            let rect = PROP_RECTS[variant][index];
            if base > u8::MAX as usize || dims[base].1 as i16 != rect[3] {
                return None;
            }
            props.push(PropDef {
                id: base as u8,
                dx: i32::from(rect[0]),
                dy: i32::from(rect[1]),
                w: i32::from(rect[2]),
                h: i32::from(rect[3]),
                frame_base: base as u16,
                counter: (index % 3) as u8,
            });
        }
        next += count;
        variants.push(props);
    }
    Some(variants)
}

/// Wave suppression zones: the first three prop rects of each variant.
fn wave_zones(variants: &[Vec<PropDef>]) -> Vec<Vec<WaveZone>> {
    let mut out = Vec::with_capacity(variants.len());
    for props in variants {
        let mut zones = Vec::with_capacity(3);
        for index in 0..props.len().min(3) {
            let prop = &props[index];
            zones.push(WaveZone {
                dx: prop.dx,
                dy: prop.dy,
                w: prop.w,
                h: prop.h,
            });
        }
        out.push(zones);
    }
    out
}

/// Drifter sprites: the shared frames no scenery draw, prop strip, or
/// wave group claims, which must form one contiguous three-frame run.
fn drifter_frames(
    dims: &[(u16, u16)],
    height_runs: &[(usize, usize)],
    frame_runs: &[(usize, usize)],
) -> Option<[u16; 3]> {
    if dims.len() > MAX_FRAMES {
        return None;
    }
    let mut claimed = [false; MAX_FRAMES];
    for &id in &SCENERY_FRAME_IDS {
        claimed[usize::from(id)] = true;
    }
    for &(start, len) in height_runs {
        if len == 3 {
            claimed[start] = true;
            claimed[start + 1] = true;
            claimed[start + 2] = true;
        }
    }
    for &(start, len) in frame_runs {
        if len == 4 {
            for offset in 0..4 {
                claimed[start + offset] = true;
            }
        }
    }
    let mut first = 0usize;
    let mut last = 0usize;
    let mut count = 0usize;
    for index in 0..dims.len() {
        if !claimed[index] {
            if count == 0 {
                first = index;
            }
            last = index;
            count += 1;
        }
    }
    if count == 3 && last - first == 2 {
        return Some([first as u16, first as u16 + 1, first as u16 + 2]);
    }
    None
}

fn spawn_layout(
    dims: &[(u16, u16)],
    height_runs: &[(usize, usize)],
    frame_runs: &[(usize, usize)],
) -> SpawnLayout {
    SpawnLayout {
        wave_type0: WAVE_TYPE0,
        wave_type0_anchors: WAVE_TYPE0_ANCHORS,
        wave_kinds: WAVE_KINDS,
        drifter: drifter_frames(dims, height_runs, frame_runs).map(|frames| DrifterSpawn {
            init: DRIFTER_INIT,
            pass: DRIFTER_PASS,
            edge: DRIFTER_EDGE,
            frames,
        }),
    }
}

/// Ambient-section values for the sections `tables` omits. The wave
/// tracks must derive (they were always required); props/zones/layout
/// stay unset when the shared bitmap's frame structure does not match,
/// which turns those features off. Zones derive only alongside
/// generated props — a blob carrying props but no zones gets no zones.
pub(crate) fn ambient_defaults(
    tables: &Tables,
    dims: &[(u16, u16)],
) -> Result<AmbientDefaults, Error> {
    let mut height_runs = [(0usize, 0usize); MAX_RUNS];
    let height_total = scan_runs(dims, true, &mut height_runs);
    let mut frame_runs = [(0usize, 0usize); MAX_RUNS];
    let frame_total = scan_runs(dims, false, &mut frame_runs);
    let height_runs = &height_runs[..height_total];
    let frame_runs = &frame_runs[..frame_total];
    let wave_tracks = if tables.section(TAG_WAVE_FRAME_TRACKS).is_none() {
        Some(wave_tracks(frame_runs).ok_or(Error::InvalidTables)?)
    } else {
        None
    };
    let (props, wave_zones) = if tables.section(TAG_PROPS).is_none() {
        match prop_variants(dims, height_runs) {
            Some(variants) => {
                let zones = if tables.section(TAG_WAVE_ZONES).is_none() {
                    Some(wave_zones(&variants))
                } else {
                    None
                };
                (Some(variants), zones)
            }
            None => (None, None),
        }
    } else {
        (None, None)
    };
    Ok(AmbientDefaults {
        wave_tracks,
        props,
        wave_zones,
        spawn: spawn_layout(dims, height_runs, frame_runs),
    })
}

#[cfg(test)]
pub(crate) fn shipped_dims() -> Vec<(u16, u16)> {
    let map = crate::corpus::read("RESOURCE.MAP");
    let data = crate::corpus::read("RESOURCE.001");
    let archive = antics_assets::archive::Archive::parse(&map, &data).unwrap();
    let tables = antics_default_pack::tables();
    let names = antics_assets::tables::parse_file_names(
        tables
            .section(antics_assets::tables::TAG_FILE_NAMES)
            .unwrap(),
    )
    .unwrap();
    let payload = archive.get(names.shared.as_deref().unwrap()).unwrap();
    antics_assets::bmp::frame_dims(payload.payload.as_slice()).unwrap()
}

#[cfg(test)]
pub(crate) fn shipped_ambient_defaults() -> AmbientDefaults {
    ambient_defaults(&antics_default_pack::tables(), &shipped_dims()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use antics_assets::tables::TAG_WAVE_ZONES;
    use antics_default_pack::{
        DEFAULT_PROPS, DEFAULT_WAVE_KINDS,
        DEFAULT_WAVE_TRACKS, DEFAULT_WAVE_TYPE0, DEFAULT_WAVE_TYPE0_ANCHORS, DEFAULT_WAVE_ZONES,
        DEFAULT_DRIFTER_EDGE, DEFAULT_DRIFTER_FRAMES, DEFAULT_DRIFTER_INIT, DEFAULT_DRIFTER_PASS,
    };

    #[test]
    fn derived_defaults_match_the_shipped_values() {

        let ambient = shipped_ambient_defaults();
        assert_eq!(ambient.wave_tracks, Some(DEFAULT_WAVE_TRACKS.clone()));
        let props = ambient.props.unwrap();
        assert_eq!(props[0], DEFAULT_PROPS[0]);
        assert_eq!(props[1], DEFAULT_PROPS[1]);
        let zones = ambient.wave_zones.unwrap();
        assert_eq!(zones[0], DEFAULT_WAVE_ZONES[0]);
        assert_eq!(zones[1], DEFAULT_WAVE_ZONES[1]);
        let spawn = ambient.spawn;
        assert_eq!(spawn.wave_type0, DEFAULT_WAVE_TYPE0);
        assert_eq!(spawn.wave_type0_anchors, DEFAULT_WAVE_TYPE0_ANCHORS);
        assert_eq!(spawn.wave_kinds, DEFAULT_WAVE_KINDS);
        let drifter = spawn.drifter.unwrap();
        assert_eq!(drifter.init, DEFAULT_DRIFTER_INIT);
        assert_eq!(drifter.pass, DEFAULT_DRIFTER_PASS);
        assert_eq!(drifter.edge, DEFAULT_DRIFTER_EDGE);
        assert_eq!(drifter.frames, DEFAULT_DRIFTER_FRAMES);
    }

    #[test]
    fn carried_sections_suppress_their_defaults() {
        let mut tables = antics_default_pack::tables();
        tables.set_section(TAG_WAVE_ZONES, vec![0; 16]);
        let ambient = ambient_defaults(&tables, &shipped_dims()).unwrap();
        assert!(ambient.wave_zones.is_none(), "carried zones suppress derive");
        assert!(ambient.props.is_some(), "absent props still derive");
    }

    #[test]
    fn failed_drifter_derivation_keeps_waves_and_props() {
        let mut dims = shipped_dims();
        dims.push((10, 10));
        let ambient = ambient_defaults(&antics_default_pack::tables(), &dims).unwrap();
        let spawn = ambient.spawn;
        assert_eq!(spawn.wave_type0, DEFAULT_WAVE_TYPE0);
        assert_eq!(spawn.drifter, None, "ambiguous drifter frames disable drifters only");
        assert!(ambient.props.is_some(), "props still derive");
        assert!(ambient.wave_tracks.is_some(), "wave tracks still derive");
    }

    #[test]
    fn structural_derivation_failures_surface_as_documented() {
        assert!(
            ambient_defaults(&antics_default_pack::tables(), &[]).is_err(),
            "no shared frames means no wave tracks"
        );
    }
}
