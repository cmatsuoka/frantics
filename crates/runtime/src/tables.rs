use alloc::vec::Vec;

use crate::error::Error;

pub const MAGIC: [u8; 4] = *b"ATBL";
pub const VERSION: u16 = 1;
pub const HEADER_LEN: usize = 8;
pub const SECTION_HEADER_LEN: usize = 8;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub tag: [u8; 4],
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    sections: Vec<Section>,
}

impl Tables {
    pub fn shipped_default() -> Self {
        Self::default()
    }

    pub fn with_blob(blob: Option<&[u8]>) -> Result<Self, Error> {
        let mut tables = Self::shipped_default();
        if let Some(blob) = blob {
            tables.merge(&Self::parse(blob)?);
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
        ordered.sort_by(|a, b| a.tag.cmp(&b.tag));
        let mut out = Vec::with_capacity(HEADER_LEN);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(ordered.len() as u16).to_le_bytes());
        for section in &ordered {
            out.extend_from_slice(&section.tag);
            out.extend_from_slice(&(section.data.len() as u32).to_le_bytes());
            out.extend_from_slice(&section.data);
        }
        out
    }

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
        let bytes = blob(&[(TAG_DEFAULT_PALETTE, &[1, 2, 3]), (*b"ZZZZ", &[9])]);
        let tables = Tables::parse(&bytes).unwrap();
        assert_eq!(tables.section(TAG_DEFAULT_PALETTE), Some(&[1, 2, 3][..]));
        assert_eq!(tables.section(*b"ZZZZ"), Some(&[9][..]));
        assert_eq!(tables.section(*b"NONE"), None);
        let encoded = tables.encode();
        assert_eq!(Tables::parse(&encoded).unwrap(), tables);
        assert_eq!(encoded[8..12], *b"DPAL");
    }

    #[test]
    fn merge_replaces_sections_and_keeps_the_rest() {
        let mut base = Tables::with_blob(Some(&blob(&[
            (TAG_TRANSITION_MATRIX, &[1]),
            (TAG_OPTION_LISTS, &[2]),
        ])))
        .unwrap();
        let overlay =
            Tables::parse(&blob(&[(TAG_OPTION_LISTS, &[7, 8]), (TAG_WIPE_ROWS, &[3])])).unwrap();
        base.merge(&overlay);
        assert_eq!(base.section(TAG_TRANSITION_MATRIX), Some(&[1][..]));
        assert_eq!(base.section(TAG_OPTION_LISTS), Some(&[7, 8][..]));
        assert_eq!(base.section(TAG_WIPE_ROWS), Some(&[3][..]));
        assert_eq!(base.len(), 3);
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
        assert!(tables.is_empty());
        assert_eq!(tables, Tables::shipped_default());
        assert_eq!(Tables::with_blob(Some(&[])), Err(Error::InvalidTables));
    }

    #[test]
    fn set_section_replaces_in_place() {
        let mut tables = Tables::shipped_default();
        tables.set_section(TAG_GRAY_RAMP, vec![1, 2]);
        tables.set_section(TAG_GRAY_RAMP, vec![3]);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables.section(TAG_GRAY_RAMP), Some(&[3][..]));
    }
}
