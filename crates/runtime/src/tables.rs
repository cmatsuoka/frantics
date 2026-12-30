//! Content tables: a compact tagged-section container holding the data-driven
//! content (transition matrices, wipe parameters, recipe pools, etc.). The
//! shipped defaults are the default pack's typed constants encoded per
//! section, and any injected blob is merged over them, so edited packs run
//! without engine changes.

use alloc::vec::Vec;

use crate::error::Error;
use crate::{ambient, palette, schedule};

pub const MAGIC: [u8; 4] = *b"ATBL";
pub const VERSION: u16 = 1;
pub const HEADER_LEN: usize = 8;
pub const SECTION_HEADER_LEN: usize = 8;

// Section tags known to the runtime; unknown tags are preserved verbatim.
pub const TAG_TRANSITION_MATRIX: [u8; 4] = *b"TRAN";
pub const TAG_OPTION_LISTS: [u8; 4] = *b"OPTL";
pub const TAG_WIPE_PARAMS: [u8; 4] = *b"WPAR";
pub const TAG_WIPE_ROWS: [u8; 4] = *b"WROW";
pub const TAG_SCENE_WIPE_IDS: [u8; 4] = *b"SWID";
pub const TAG_RECIPE_POOL: [u8; 4] = *b"RECP";
pub const TAG_ADS_REGISTRY: [u8; 4] = *b"ADSR";
pub const TAG_HOLIDAY_RECTS: [u8; 4] = *b"HOLR";
pub const TAG_BACKGROUND_MOVIES: [u8; 4] = *b"BMOV";
pub const TAG_WAVE_FRAME_TRACKS: [u8; 4] = *b"WFRM";
pub const TAG_DEFAULT_PALETTE: [u8; 4] = *b"DPAL";
pub const TAG_GRAY_RAMP: [u8; 4] = *b"GRAM";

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
    /// The shipped default tables, assembled from the default pack's typed
    /// content constants. The gag registry is not among them: without an
    /// injected `ADSR` section the runtime derives it from the pack's
    /// record list.
    pub fn shipped_default() -> Self {
        let mut tables = Self::default();
        tables.set_section(
            TAG_RECIPE_POOL,
            schedule::encode_recipes(&schedule::DEFAULT_RECIPES),
        );
        tables.set_section(
            TAG_TRANSITION_MATRIX,
            schedule::encode_transition(&schedule::DEFAULT_TRANSITION),
        );
        tables.set_section(
            TAG_OPTION_LISTS,
            schedule::encode_option_lists(&schedule::DEFAULT_OPTION_LISTS),
        );
        tables.set_section(
            TAG_WIPE_PARAMS,
            schedule::encode_wipe_params(&schedule::DEFAULT_WIPE_PARAMS),
        );
        tables.set_section(
            TAG_WIPE_ROWS,
            schedule::encode_wipe_rows(&schedule::DEFAULT_WIPE_ROWS),
        );
        tables.set_section(
            TAG_SCENE_WIPE_IDS,
            schedule::encode_scene_wipes(&schedule::DEFAULT_SCENE_WIPES),
        );
        tables.set_section(
            TAG_BACKGROUND_MOVIES,
            ambient::encode_background_movies(&ambient::DEFAULT_BACKGROUND_MOVIES),
        );
        tables.set_section(
            TAG_HOLIDAY_RECTS,
            ambient::encode_holiday_anchors(&ambient::DEFAULT_HOLIDAY_ANCHORS),
        );
        tables.set_section(
            TAG_WAVE_FRAME_TRACKS,
            ambient::encode_wave_tracks(&ambient::DEFAULT_WAVE_TRACKS),
        );
        tables.set_section(
            TAG_DEFAULT_PALETTE,
            palette::encode_default_palette(&palette::DEFAULT_PALETTE),
        );
        tables.set_section(TAG_GRAY_RAMP, palette::encode_gray_ramp());
        tables
    }

    /// Default tables with an optional injected blob merged on top.
    pub fn with_blob(blob: Option<&[u8]>) -> Result<Self, Error> {
        let mut tables = Self::shipped_default();
        if let Some(blob) = blob {
            if !blob.is_empty() {
                tables.merge(&Self::parse(blob)?);
            }
        }
        Ok(tables)
    }

    pub fn parse(blob: &[u8]) -> Result<Self, Error> {
        if blob.len() < HEADER_LEN || blob[..4] != MAGIC {
            return Err(Error::InvalidTables);
        }
        let version = u16::from_le_bytes([blob[4], blob[5]]);
        if version != VERSION {
            return Err(Error::InvalidTables);
        }
        let count = u16::from_le_bytes([blob[6], blob[7]]) as usize;
        if count > (blob.len() - HEADER_LEN) / SECTION_HEADER_LEN {
            return Err(Error::InvalidTables);
        }
        let mut sections: Vec<Section> = Vec::with_capacity(count);
        let mut tags: Vec<[u8; 4]> = Vec::with_capacity(count);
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
            tags.push(tag);
            sections.push(Section {
                tag,
                data: blob[header_end..end].to_vec(),
            });
            cursor = end;
        }
        if cursor != blob.len() {
            return Err(Error::InvalidTables);
        }
        tags.sort_unstable();
        if tags.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Error::InvalidTables);
        }
        Ok(Self { sections })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut ordered = self.sections.clone();
        ordered.sort_by(|a, b| a.tag.cmp(&b.tag));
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
    fn merge_replaces_sections_and_keeps_the_rest() {
        let defaults = Tables::shipped_default();
        let recipe_pool = defaults.section(TAG_RECIPE_POOL).unwrap().to_vec();
        let mut base = Tables::with_blob(Some(&blob(&[
            (TAG_TRANSITION_MATRIX, &[1]),
            (TAG_OPTION_LISTS, &[2]),
        ])))
        .unwrap();
        assert_eq!(base.section(TAG_TRANSITION_MATRIX), Some(&[1][..]));
        assert_eq!(base.section(TAG_OPTION_LISTS), Some(&[2][..]));
        assert_eq!(base.section(TAG_RECIPE_POOL), Some(recipe_pool.as_slice()));
        let overlay =
            Tables::parse(&blob(&[(TAG_OPTION_LISTS, &[7, 8]), (*b"ZZZZ", &[3])])).unwrap();
        base.merge(&overlay);
        assert_eq!(base.section(TAG_TRANSITION_MATRIX), Some(&[1][..]));
        assert_eq!(base.section(TAG_OPTION_LISTS), Some(&[7, 8][..]));
        assert_eq!(base.section(*b"ZZZZ"), Some(&[3][..]));
        assert_eq!(base.len(), defaults.len() + 1);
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
    fn empty_blob_selects_the_built_in_defaults() {
        let tables = Tables::with_blob(None).unwrap();
        assert_eq!(tables, Tables::shipped_default());
        assert_eq!(
            Tables::with_blob(Some(&[])).unwrap(),
            Tables::shipped_default()
        );
        let defaults = Tables::shipped_default();
        assert_eq!(defaults.section(TAG_RECIPE_POOL).unwrap().len(), 80 * 17);
        assert_eq!(defaults.section(TAG_TRANSITION_MATRIX).unwrap().len(), 72);
        assert_eq!(defaults.section(TAG_WIPE_PARAMS).unwrap().len(), 35 * 3);
        assert_eq!(defaults.section(TAG_SCENE_WIPE_IDS).unwrap().len(), 12);
        assert!(defaults.section(TAG_OPTION_LISTS).unwrap().len() > 2);
        assert!(defaults.section(TAG_WIPE_ROWS).unwrap().len() > 2);
        assert!(defaults.section(TAG_ADS_REGISTRY).is_none());
        assert_eq!(defaults.section(TAG_HOLIDAY_RECTS).unwrap().len(), 4 * 10);
        assert_eq!(defaults.section(TAG_DEFAULT_PALETTE).unwrap().len(), 16 * 3);
        assert_eq!(defaults.section(TAG_GRAY_RAMP).unwrap().len(), 64);
        assert_eq!(defaults.section(TAG_WAVE_FRAME_TRACKS).unwrap().len(), 24);
        assert!(defaults.section(TAG_BACKGROUND_MOVIES).unwrap().len() > 5);
    }

    #[test]
    fn set_section_replaces_in_place() {
        let mut tables = Tables::shipped_default();
        let base = tables.len();
        tables.set_section(*b"TEST", vec![1, 2]);
        tables.set_section(*b"TEST", vec![3]);
        assert_eq!(tables.len(), base + 1);
        assert_eq!(tables.section(*b"TEST"), Some(&[3][..]));
    }

    #[test]
    fn shipped_default_matches_the_frozen_wire_image() {
        let expected: &[u8] = include_bytes!("../testdata/default-tables.atbl");
        assert_eq!(Tables::shipped_default().encode().as_slice(), expected);
    }
}
