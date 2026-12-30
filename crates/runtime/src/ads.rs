//! ADS gag script engine: loads gag packs, runs their instruction
//! sequences against TTM sprite instances, and exposes a registry mapping
//! gag type ids to loadable assets.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use antics_assets::ads::{Ads, AdsItem};

use crate::error::Error;
use crate::host::AssetSource;
use crate::rng::Rng;
use crate::tables::{Tables, TAG_ADS_REGISTRY};
use crate::ttm::{NodeTick, ObjectRegistry, TtmHost, TtmNode, TtmObject, TtmState};

/// Maximum number of gag packs resident at once.
pub const MAX_SLOTS: usize = 10;
/// Maximum number of sequences per pack.
pub const MAX_SEQUENCES: usize = 80;

// Instruction opcodes and sentinel words of the gag bytecode.
/// Marks a sequence state that has not run yet; cleared on first tick.
const SETUP_BIT: u16 = 8;
const SEPARATOR: u16 = 0xFFFF;
/// Ends an AND-style predicate chain.
const SECTION_END: u16 = 0x1420;
/// Joins alternative predicates (OR semantics).
const THEN: u16 = 0x1430;
/// Terminates a chance-option list.
const OPTION_END: u16 = 0x30FF;
const OP_PLAY_RESTORE: u16 = 0x2000;
const OP_PLAY: u16 = 0x2005;
const OP_INACTIVE: u16 = 0x2010;
const OP_KILL: u16 = 0x2015;
const OP_RESET: u16 = 0x2020;
const OP_SEND_BACK: u16 = 0x4000;
const OP_BRING_FRONT: u16 = 0x4010;
const OP_CHANCE: u16 = 0x3010;
const OP_NULL_OPTION: u16 = 0x3020;

/// One spawned sprite instance: a TTM node plus the loop count predicates
/// read.
#[derive(Clone, Debug)]
pub struct GagSprite {
    pub node: TtmNode,
    pub loop_counter: i32,
}

impl GagSprite {
    pub fn new(key: u16, payload: u16, page: i32) -> Self {
        Self {
            node: TtmNode::with_state(key, payload, page, 0, 0),
            loop_counter: 0,
        }
    }

    fn is_active(&self) -> bool {
        self.node.node_type != 6 && matches!(self.node.play_state, 1 | 2 | 3 | 5)
    }

    /// Returns the node to its spawn-time defaults.
    pub fn reset(&mut self) {
        let node = &mut self.node;
        node.current_page = node.base_page;
        node.pending_page = -1;
        node.last_armed = -1;
        node.marker = false;
        node.idle_latch = false;
        node.node_type = 0;
        node.play_state = 0;
        node.countdown = 0;
        node.retire_deadline = 0;
        node.interval = 0;
        node.deadline = 0;
        node.saved_color = 0;
        node.pen_fg = 0;
        node.pen_bg = 0;
        node.motion_word = 0;
        node.clip = Default::default();
        self.loop_counter = 0;
    }
}

/// One decoded gag sequence with precomputed block closings.
#[derive(Clone, Debug)]
struct Sequence {
    id: u16,
    items: Vec<AdsItem>,
    close: Vec<Option<usize>>,
}

/// Opcodes that open a guard block.
fn is_guard_opcode(word: u16) -> bool {
    matches!(
        word,
        0x1010 | 0x1020 | 0x1030 | 0x1040 | 0x1050 | 0x1060 | 0x1070 | 0x1080
    )
}

/// Opcodes that open a conditional section.
fn is_section_opcode(word: u16) -> bool {
    matches!(
        word,
        0x1310
            | 0x1320
            | 0x1330
            | 0x1340
            | 0x1350
            | 0x1360
            | 0x1370
            | 0x1380
            | 0x1390
            | 0x13A0
            | 0x13A1
            | 0x13B0
            | 0x13B1
            | 0x13C0
            | 0x13C1
    )
}

/// Pairs each opening guard/section opcode with its closing word using a
/// stack; a section directly followed by a separator stays unstacked.
fn compute_closes(items: &[AdsItem]) -> Vec<Option<usize>> {
    #[derive(Copy, Clone, PartialEq, Eq)]
    enum Kind {
        Section,
        Guard,
    }
    let mut closes = vec![None; items.len()];
    let mut stack: Vec<(usize, Kind)> = Vec::new();
    for index in 0..items.len() {
        let word = items[index].word0;
        if is_guard_opcode(word) {
            stack.push((index, Kind::Guard));
        } else if is_section_opcode(word) {
            let next_sep = items
                .get(index + 1)
                .is_some_and(|item| item.word0 == SECTION_END || item.word0 == THEN);
            if !next_sep {
                stack.push((index, Kind::Section));
            }
        } else if word == 0x1510 {
            if let Some(&(_, Kind::Section)) = stack.last() {
                let (open, _) = stack.pop().unwrap_or((0, Kind::Section));
                closes[open] = Some(index);
            }
        } else if word == 0x1520 {
            if let Some(&(_, Kind::Guard)) = stack.last() {
                let (open, _) = stack.pop().unwrap_or((0, Kind::Guard));
                closes[open] = Some(index);
            }
        }
    }
    closes
}

impl Sequence {
    fn new(id: u16, items: Vec<AdsItem>) -> Self {
        let close = compute_closes(&items);
        Self { id, items, close }
    }
}

/// One loaded gag pack: TTM objects, the sprite instances they spawn, and
/// the sequences that drive them.
struct GagSlot {
    objects: ObjectRegistry,
    sprites: Vec<GagSprite>,
    order: Vec<usize>,
    raw_sequences: Vec<(u16, Vec<AdsItem>)>,
    labels: Vec<Vec<u8>>,
    sequences: Vec<Sequence>,
    states: Vec<u16>,
    override_entries: Vec<u16>,
    overrides: Vec<Option<usize>>,
    sub_objects: Vec<Vec<usize>>,
    built: bool,
}

fn find_sprite(sprites: &[GagSprite], key1: u16, key2: u16) -> Option<usize> {
    sprites
        .iter()
        .position(|sprite| sprite.node.object_key == key1 && sprite.node.payload == key2)
}

impl GagSlot {
    /// Parses the pack header, loads each object's payload through the
    /// source, and spawns its sprite instances; any failure rejects the
    /// whole pack.
    fn load(ads: Ads, source: &dyn AssetSource) -> Option<Self> {
        let Ads {
            res,
            sequences,
            tags,
            ..
        } = ads;
        let mut objects = ObjectRegistry::new();
        let mut sprites = Vec::new();
        for (key, name) in res {
            let name_str = core::str::from_utf8(&name).ok()?;
            let payload = source.load(name_str)?;
            let object = TtmObject::parse(key, &name, payload).ok()?;
            for spawn in object.spawns() {
                sprites.push(GagSprite::new(spawn.key, spawn.id, i32::from(spawn.page)));
            }
            objects.push(object);
        }
        let mut raw_sequences = Vec::with_capacity(sequences.len().min(MAX_SEQUENCES));
        let mut labels = Vec::with_capacity(tags.len().min(MAX_SEQUENCES));
        let mut tags = tags.into_iter();
        for (index, sequence) in sequences.into_iter().take(MAX_SEQUENCES).enumerate() {
            let (id, label) = match tags.next() {
                Some((id, label)) => (id, Some(label)),
                None => (if index == 0 { 1 } else { 0 }, None),
            };
            let mut items = sequence;
            if id != 1 && !items.is_empty() {
                items.remove(0);
            }
            raw_sequences.push((id, items));
            if let Some(label) = label {
                labels.push(label);
            }
        }
        let order = (0..sprites.len()).collect();
        Some(Self {
            objects,
            sprites,
            order,
            raw_sequences,
            labels,
            sequences: Vec::new(),
            states: Vec::new(),
            override_entries: Vec::new(),
            overrides: Vec::new(),
            sub_objects: Vec::new(),
            built: false,
        })
    }

    /// Decodes the sequences once, records which sprites each sequence
    /// plays, and initializes per-sequence states.
    fn build(&mut self) {
        if self.built {
            return;
        }
        let mut sequences = Vec::with_capacity(self.raw_sequences.len());
        for (id, items) in self.raw_sequences.drain(..) {
            sequences.push(Sequence::new(id, items));
        }
        let count = sequences.len();
        let mut sub_objects = Vec::with_capacity(count);
        for sequence in &sequences {
            let mut list: Vec<usize> = Vec::new();
            for item in &sequence.items {
                if item.word0 == OP_PLAY_RESTORE || item.word0 == OP_PLAY {
                    if item.payload.len() >= 2 {
                        if let Some(index) =
                            find_sprite(&self.sprites, item.payload[0], item.payload[1])
                        {
                            if !list.contains(&index) {
                                list.push(index);
                            }
                        }
                    }
                }
            }
            sub_objects.push(list);
        }
        self.sequences = sequences;
        self.states = vec![SETUP_BIT; count];
        self.override_entries = vec![0; count];
        self.overrides = vec![None; count];
        self.sub_objects = sub_objects;
        for sprite in &mut self.sprites {
            sprite.reset();
        }
        self.built = true;
    }

    fn resolve(&self, sub_id: u16) -> Option<usize> {
        self.sequences
            .iter()
            .position(|sequence| sequence.id == sub_id)
    }

    /// One frame: applies each sequence's state to its sprites (state 3
    /// resets them), then runs sequences in the running state from their
    /// entry point.
    fn tick_scripts(
        &mut self,
        global: u16,
        channels: [u16; 2],
        rng: &mut Rng,
        frame_counter: u32,
    ) {
        if !self.built {
            return;
        }
        let count = self.sequences.len();
        for index in 0..count {
            let state = self.states[index] & !SETUP_BIT;
            for &sprite_index in &self.sub_objects[index] {
                if state == 3 {
                    self.sprites[sprite_index].reset();
                } else {
                    self.sprites[sprite_index].node.node_type = state as u8;
                }
            }
        }
        for index in 0..count {
            let full = self.states[index];
            let mut state_local;
            let mut start;
            if full & SETUP_BIT == 0 {
                state_local = full;
                start = legacy_start(&self.sequences[index].items);
            } else {
                state_local = full & !SETUP_BIT;
                self.states[index] = state_local;
                start = 0;
            }
            if let Some(override_index) = self.overrides[index] {
                start = override_index;
            }
            if state_local == 3 || state_local == 4 {
                self.states[index] = 1;
                state_local = 1;
            }
            if state_local == 1 {
                let seqs: &[Sequence] = &self.sequences;
                let end = seqs[index].items.len();
                let mut runner = Runner {
                    sequences: seqs,
                    sprites: &mut self.sprites,
                    order: &mut self.order,
                    states: &mut self.states,
                    override_entries: &mut self.override_entries,
                    overrides: &mut self.overrides,
                    global,
                    channels,
                };
                let _ = runner.exec_range(index, start, end, rng, frame_counter);
            }
        }
    }
}

/// Entry point for pre-armed sequences: resumes after the first 0x0005
/// marker, or from the top if none appears before the separator.
fn legacy_start(items: &[AdsItem]) -> usize {
    for (index, item) in items.iter().enumerate() {
        if item.word0 == 0x0005 {
            return index + 1;
        }
        if item.word0 == SEPARATOR {
            break;
        }
    }
    0
}

/// Borrows a slot's mutable state to execute one sequence's instruction
/// range.
struct Runner<'a> {
    sequences: &'a [Sequence],
    sprites: &'a mut Vec<GagSprite>,
    order: &'a mut Vec<usize>,
    states: &'a mut [u16],
    override_entries: &'a mut [u16],
    overrides: &'a mut [Option<usize>],
    global: u16,
    channels: [u16; 2],
}

impl Runner<'_> {
    fn resolve(&self, sub_id: u16) -> Option<usize> {
        self.sequences
            .iter()
            .position(|sequence| sequence.id == sub_id)
    }

    fn find_sprite(&self, key1: u16, key2: u16) -> Option<usize> {
        find_sprite(self.sprites, key1, key2)
    }

    /// Evaluates one guard opcode: counter/global/channel comparisons, or
    /// a relation between the referenced sprite and its play state or loop
    /// count.
    fn eval_predicate(&self, sequence_index: usize, item: &AdsItem) -> bool {
        let opcode = item.word0;
        let arg = item.payload.first().copied().unwrap_or(0);
        match opcode {
            0x1080 => self.override_entries[sequence_index] <= arg,
            0x1380 => (self.global as i16) <= (arg as i16),
            0x1390 => (self.global as i16) >= (arg as i16),
            0x13A0 | 0x13A1 => {
                let index = (opcode & 0x0F) as usize;
                self.channels.get(index).copied().unwrap_or(0) <= arg
            }
            0x13B0 | 0x13B1 => {
                let index = (opcode & 0x0F) as usize;
                self.channels.get(index).copied().unwrap_or(0) >= arg
            }
            0x13C0 | 0x13C1 => {
                let index = (opcode & 0x0F) as usize;
                self.channels.get(index).copied().unwrap_or(0) == arg
            }
            _ => {
                let key1 = item.payload.first().copied().unwrap_or(0);
                let key2 = item.payload.get(1).copied().unwrap_or(0);
                let sprite = self.find_sprite(key1, key2);
                let sprite_type = sprite
                    .map(|index| self.sprites[index].node.play_state)
                    .unwrap_or(0);
                let loops = sprite
                    .map(|index| self.sprites[index].loop_counter)
                    .unwrap_or(0);
                let exists = sprite.is_some();
                match opcode & 0xF0 {
                    0x10 => exists && sprite_type == 5,
                    0x20 => !exists || sprite_type != 5,
                    0x30 => !exists || loops == 0,
                    0x40 => exists && loops != 0,
                    0x50 => exists && sprite_type == 4,
                    0x60 => !exists || sprite_type == 4 || sprite_type == 0,
                    0x70 => exists && matches!(sprite_type, 1 | 2 | 3),
                    _ => false,
                }
            }
        }
    }

    /// Evaluates a predicate chain: THEN words join alternatives (OR),
    /// SECTION_END words require all predicates (AND); returns the region
    /// start and the chain result.
    fn eval_chain(
        &self,
        sequence_index: usize,
        items: &[AdsItem],
        start: usize,
    ) -> Option<(usize, bool)> {
        let mut index = start;
        let mut flag = false;
        let mut forced = false;
        'evaluate: loop {
            if index >= items.len() {
                return None;
            }
            if self.eval_predicate(sequence_index, &items[index]) {
                flag = true;
            }
            index += 1;
            loop {
                if index >= items.len() {
                    return None;
                }
                let word = items[index].word0;
                if word != THEN && word != SECTION_END {
                    return Some((index, flag || forced));
                }
                if !flag {
                    if word == THEN {
                        index += 1;
                        if index >= items.len() {
                            return None;
                        }
                        continue 'evaluate;
                    }
                    index += 1;
                    if index >= items.len() {
                        return None;
                    }
                    index += 1;
                    if index >= items.len() {
                        return None;
                    }
                    continue;
                } else if word == THEN {
                    forced = true;
                    index += 1;
                    if index >= items.len() {
                        return None;
                    }
                    index += 1;
                    if index >= items.len() {
                        return None;
                    }
                    continue;
                } else {
                    flag = false;
                    index += 1;
                    if index >= items.len() {
                        return None;
                    }
                    continue 'evaluate;
                }
            }
        }
    }

    /// mode 0 starts playback, negative modes retire after that many
    /// frames, positive modes count down that many loops.
    fn apply_behavior(&mut self, sprite_index: usize, mode: i16, frame_counter: u32) {
        let Some(sprite) = self.sprites.get_mut(sprite_index) else {
            return;
        };
        if mode == 0 {
            sprite.node.play_state = 1;
        } else if mode < 0 {
            sprite.node.play_state = 3;
            let delay = (-(mode as i32)) as u32;
            sprite.node.retire_deadline = frame_counter.wrapping_add(delay);
        } else {
            sprite.node.play_state = 2;
            sprite.node.countdown = (mode as u16).wrapping_sub(1);
        }
        sprite.loop_counter = sprite.loop_counter.wrapping_add(1);
    }

    /// Reorders the draw order: to the tail (back) or the head (front).
    fn move_sprite(&mut self, sprite_index: usize, to_tail: bool) {
        if let Some(position) = self
            .order
            .iter()
            .position(|&index| index == sprite_index)
        {
            self.order.remove(position);
            if to_tail {
                self.order.push(sprite_index);
            } else {
                self.order.insert(0, sprite_index);
            }
        }
    }

    /// Executes items in [start, end): sprite ops, sequence control ops,
    /// weighted chance blocks, and guard/section chains. Returns whether
    /// execution left the range before its end.
    fn exec_range(
        &mut self,
        sequence_index: usize,
        start: usize,
        end: usize,
        rng: &mut Rng,
        frame_counter: u32,
    ) -> bool {
        let seqs = self.sequences;
        let items = &seqs[sequence_index].items;
        let closes = &seqs[sequence_index].close;
        let mut index = start;
        while index < end {
            let opcode = items[index].word0;
            match opcode {
                SEPARATOR | 0x0000 => return true,
                0x1510 | 0x1520 | SECTION_END | THEN | OP_NULL_OPTION => return true,
                0x0001 | 0x0005 => {
                    index += 1;
                }
                0xF000 => {
                    self.states[sequence_index] = 2;
                    return true;
                }
                0xF010 => {
                    let selector = items[index].payload.first().copied().unwrap_or(0xFFFF);
                    let target = if selector == 0xFFFF {
                        Some(sequence_index)
                    } else {
                        self.resolve(selector)
                    };
                    if let Some(target_index) = target {
                        self.states[target_index] = 2;
                    }
                    if target == Some(sequence_index) {
                        return true;
                    }
                    index += 1;
                }
                0xF200 | 0xF210 => {
                    let selector = items[index].payload.first().copied().unwrap_or(0);
                    if let Some(target_index) = self.resolve(selector) {
                        let value = if opcode == 0xF200 { 4 } else { 3 };
                        self.states[target_index] =
                            (self.states[target_index] & SETUP_BIT) | value;
                    }
                    index += 1;
                }
                OP_PLAY_RESTORE | OP_PLAY => {
                    let key1 = items[index].payload.first().copied().unwrap_or(0);
                    let key2 = items[index].payload.get(1).copied().unwrap_or(0);
                    let mode = items[index].payload.get(2).copied().unwrap_or(0) as i16;
                    if let Some(sprite_index) = self.find_sprite(key1, key2) {
                        if opcode == OP_PLAY_RESTORE {
                            let base = self.sprites[sprite_index].node.base_page;
                            self.sprites[sprite_index].node.current_page = base;
                        }
                        self.apply_behavior(sprite_index, mode, frame_counter);
                    }
                    index += 1;
                }
                OP_INACTIVE | OP_KILL | OP_RESET | OP_SEND_BACK | OP_BRING_FRONT => {
                    let key1 = items[index].payload.first().copied().unwrap_or(0);
                    let key2 = items[index].payload.get(1).copied().unwrap_or(0);
                    if let Some(sprite_index) = self.find_sprite(key1, key2) {
                        match opcode {
                            OP_INACTIVE => self.sprites[sprite_index].node.play_state = 0,
                            OP_KILL => self.sprites[sprite_index].node.play_state = 5,
                            OP_RESET => self.sprites[sprite_index].reset(),
                            OP_SEND_BACK => self.move_sprite(sprite_index, true),
                            OP_BRING_FRONT => self.move_sprite(sprite_index, false),
                            _ => {}
                        }
                    }
                    index += 1;
                }
                OP_CHANCE => {
                    let mut option_end = index + 1;
                    while option_end < end && items[option_end].word0 != OPTION_END {
                        option_end += 1;
                    }
                    if option_end >= end {
                        return true;
                    }
                    let mut total: u32 = 0;
                    for option in index + 1..option_end {
                        total = total.wrapping_add(option_weight(items, option) as u32);
                    }
                    if total != 0 {
                        let mut roll = (rng.next_u16() as u32 % total) + 1;
                        let mut chosen = None;
                        for option in index + 1..option_end {
                            let weight = option_weight(items, option) as u32;
                            if roll <= weight {
                                chosen = Some(option);
                                break;
                            }
                            roll -= weight;
                        }
                        if let Some(option) = chosen {
                            if items[option].word0 != OP_NULL_OPTION {
                                let _ = self.exec_range(
                                    sequence_index,
                                    option,
                                    option + 1,
                                    rng,
                                    frame_counter,
                                );
                            }
                        }
                    }
                    index = option_end + 1;
                }
                word if is_guard_opcode(word) => {
                    let Some((region_start, result)) =
                        self.eval_chain(sequence_index, items, index)
                    else {
                        return true;
                    };
                    let predicted = region_start.saturating_sub(1);
                    let close = closes
                        .get(predicted)
                        .and_then(|close| *close)
                        .or_else(|| closes.get(index).and_then(|close| *close));
                    let Some(close_index) = close else {
                        return true;
                    };
                    if result {
                        self.override_entries[sequence_index] =
                            self.override_entries[sequence_index].wrapping_add(1);
                        self.overrides[sequence_index] = Some(index);
                        if region_start < close_index {
                            let _ = self.exec_range(
                                sequence_index,
                                region_start,
                                close_index,
                                rng,
                                frame_counter,
                            );
                        }
                        return true;
                    }
                    self.override_entries[sequence_index] = 0;
                    self.overrides[sequence_index] = None;
                    index = close_index.saturating_add(1);
                }
                word if is_section_opcode(word) => {
                    let Some((region_start, result)) =
                        self.eval_chain(sequence_index, items, index)
                    else {
                        return true;
                    };
                    let predicted = region_start.saturating_sub(1);
                    let close = closes
                        .get(predicted)
                        .and_then(|close| *close)
                        .or_else(|| closes.get(index).and_then(|close| *close));
                    let Some(close_index) = close else {
                        return true;
                    };
                    if result && region_start < close_index {
                        let stopped = self.exec_range(
                            sequence_index,
                            region_start,
                            close_index,
                            rng,
                            frame_counter,
                        );
                        if stopped {
                            return true;
                        }
                    }
                    index = close_index.saturating_add(1);
                }
                _ => return true,
            }
        }
        false
    }
}

/// Weight word of a chance option; its position depends on the option's
/// opcode.
fn option_weight(items: &[AdsItem], index: usize) -> u16 {
    let word_offset = match items[index].word0 {
        OP_PLAY_RESTORE | OP_PLAY => 4,
        OP_NULL_OPTION => 1,
        _ => 3,
    };
    word_at_offset(items, index, word_offset)
}

/// Reads the nth word of an item stream, spanning items as needed.
fn word_at_offset(items: &[AdsItem], index: usize, mut offset: usize) -> u16 {
    let mut position = index;
    loop {
        let Some(item) = items.get(position) else {
            return 0;
        };
        let words = 1 + item.payload.len();
        if offset == 0 {
            return item.word0;
        }
        if offset < words {
            return item.payload[offset - 1];
        }
        offset -= words;
        position += 1;
    }
}

/// Runs loaded gag packs: at most MAX_SLOTS resident, one active; scripts
/// tick against the shared TTM state each frame. Handles are 1-based slot
/// indices.
pub struct AdsEngine {
    slots: Vec<Option<GagSlot>>,
    active_slot: Option<usize>,
    ttm_state: TtmState,
    global: u16,
    channels: [u16; 2],
}

impl Default for AdsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AdsEngine {
    pub fn new() -> Self {
        let mut slots = Vec::with_capacity(MAX_SLOTS);
        for _ in 0..MAX_SLOTS {
            slots.push(None);
        }
        Self {
            slots,
            active_slot: None,
            ttm_state: TtmState::new(),
            global: 0,
            channels: [0; 2],
        }
    }

    /// Variable readable by guard opcodes.
    pub fn set_global(&mut self, value: u16) {
        self.global = value;
    }

    /// One of two channel variables readable by guard opcodes.
    pub fn set_channel(&mut self, index: usize, value: u16) {
        if let Some(channel) = self.channels.get_mut(index) {
            *channel = value;
        }
    }

    pub fn set_panorama_origin(&mut self, x: u16, y: u16) {
        self.ttm_state.set_panorama_origin(x, y);
    }

    /// Parses the payload, spawns its sprites, and reserves a free slot.
    pub fn load(&mut self, source: &dyn AssetSource, name: &[u8]) -> Option<u16> {
        let name = core::str::from_utf8(name).ok()?;
        let payload = source.load(name)?;
        let ads = Ads::parse(payload).ok()?;
        let slot_index = self.slots.iter().position(Option::is_none)?;
        let slot = GagSlot::load(ads, source)?;
        self.slots[slot_index] = Some(slot);
        Some((slot_index + 1) as u16)
    }

    /// Builds the pack if needed and makes it the active slot.
    pub fn select(&mut self, handle: u16) -> bool {
        let Some(slot_index) = handle.checked_sub(1).map(|value| value as usize) else {
            return false;
        };
        let Some(slot) = self.slots.get_mut(slot_index).and_then(Option::as_mut) else {
            return false;
        };
        slot.build();
        self.active_slot = Some(slot_index);
        true
    }

    pub fn active_slot(&self) -> Option<usize> {
        self.active_slot
    }

    pub fn active_sequence_labels(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.active_slot_ref().into_iter().flat_map(|slot| {
            slot.labels
                .iter()
                .enumerate()
                .filter_map(move |(index, label)| {
                    slot.states
                        .get(index)
                        .is_some_and(|state| state & !SETUP_BIT == 1)
                        .then_some(label.as_slice())
                })
        })
    }

    pub fn active_object_names(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.active_slot_ref().into_iter().flat_map(|slot| {
            slot.objects
                .objects()
                .iter()
                .filter_map(move |object| {
                    slot.sprites
                        .iter()
                        .any(|sprite| {
                            sprite.node.object_key == object.key && sprite.is_active()
                        })
                        .then_some(object.name.as_slice())
                })
        })
    }

    pub fn active_file(&self) -> Option<&[u8]> {
        self.ttm_state.active_file.as_deref()
    }

    pub fn dispose(&mut self, handle: u16) {
        let Some(slot_index) = handle.checked_sub(1).map(|value| value as usize) else {
            return;
        };
        if slot_index < self.slots.len() {
            self.slots[slot_index] = None;
        }
        if self.active_slot == Some(slot_index) {
            self.active_slot = None;
        }
    }

    fn active_slot_mut(&mut self) -> Option<&mut GagSlot> {
        let index = self.active_slot?;
        self.slots.get_mut(index).and_then(Option::as_mut)
    }

    fn active_slot_ref(&self) -> Option<&GagSlot> {
        let index = self.active_slot?;
        self.slots.get(index).and_then(Option::as_ref)
    }

    /// Arms a sequence: its sprites reset and the script runs from the top
    /// on the next tick.
    pub fn arm(&mut self, sub_id: u16) -> bool {
        self.set_state_a(sub_id, 3)
    }

    /// Sets the sequence state, preserving the setup bit and clearing any
    /// guard override.
    pub fn set_state_a(&mut self, sub_id: u16, value: u16) -> bool {
        let Some(slot) = self.active_slot_mut() else {
            return false;
        };
        let Some(index) = slot.resolve(sub_id) else {
            return false;
        };
        slot.overrides[index] = None;
        slot.states[index] = (slot.states[index] & SETUP_BIT) | value;
        true
    }

    /// Sets the sequence state outright and clears any guard override, but
    /// is ignored while the sequence still holds only its setup bit; unlike
    /// `set_state_a`, this clears the setup bit along with the rest of the
    /// state word.
    pub fn set_state_b(&mut self, sub_id: u16, value: u16) -> bool {
        let Some(slot) = self.active_slot_mut() else {
            return false;
        };
        let Some(index) = slot.resolve(sub_id) else {
            return false;
        };
        slot.overrides[index] = None;
        if slot.states[index] != SETUP_BIT {
            slot.states[index] = value;
        }
        true
    }

    pub fn sequence_state(&self, sub_id: u16) -> Option<u16> {
        let slot = self.active_slot_ref()?;
        let index = slot.resolve(sub_id)?;
        slot.states.get(index).copied()
    }

    pub fn sprite_count(&self) -> usize {
        self.active_slot_ref()
            .map(|slot| slot.sprites.len())
            .unwrap_or(0)
    }

    pub fn sprites(&self) -> &[GagSprite] {
        self.active_slot_ref()
            .map(|slot| slot.sprites.as_slice())
            .unwrap_or(&[])
    }

    /// One frame: runs armed scripts, then animates each sprite in draw
    /// order through the TTM engine, retiring sprites whose delay expired.
    /// Returns whether anything drew.
    pub fn tick(
        &mut self,
        host: &mut dyn TtmHost,
        rng: &mut Rng,
        frame_counter: u32,
    ) -> bool {
        let Some(slot_index) = self.active_slot else {
            return false;
        };
        let global = self.global;
        let channels = self.channels;
        if let Some(Some(slot)) = self.slots.get_mut(slot_index) {
            slot.tick_scripts(global, channels, rng, frame_counter);
        } else {
            return false;
        }
        let Self {
            slots, ttm_state, ..
        } = self;
        let Some(Some(slot)) = slots.get_mut(slot_index) else {
            return false;
        };
        let GagSlot {
            objects,
            sprites,
            order,
            ..
        } = slot;
        let mut drew = false;
        for position in 0..order.len() {
            let sprite_index = order[position];
            let sprite = &mut sprites[sprite_index];
            sprite.node.last_armed = -1;
            let kind = sprite.node.node_type;
            let sprite_type = sprite.node.play_state;
            if !sprite.is_active() {
                if kind != 6 && kind != 5 && sprite_type == 4 {
                    sprite.node.play_state = 0;
                }
                continue;
            }
            let has_object = objects.get(sprite.node.object_key).is_some();
            let tick = if has_object {
                objects.tick_node(&mut sprite.node, ttm_state, host, rng, frame_counter)
            } else {
                NodeTick {
                    ran: true,
                    executed_page: None,
                    finished: false,
                    advanced: false,
                    current_page: sprite.node.current_page,
                }
            };
            if !has_object && sprite.node.node_type != 5 {
                sprite.node.pending_page = sprite.node.base_page;
                sprite.node.play_state = 4;
            }
            if sprite_type == 3
                && sprite.node.retire_deadline != 0
                && sprite.node.retire_deadline <= frame_counter
            {
                sprite.node.play_state = 4;
            }
            if tick.finished {
                drew = true;
            }
        }
        host.set_clip(
            0,
            0,
            ttm_state.canvas_width.saturating_sub(1),
            ttm_state.canvas_height.saturating_sub(1),
        );
        drew
    }

    /// True when the sequence finished or none of its sprites is live and
    /// unmarked; a live unmarked sprite keeps it running.
    pub fn done(&self, sub_id: u16) -> bool {
        let Some(slot) = self.active_slot_ref() else {
            return false;
        };
        let Some(index) = slot.resolve(sub_id) else {
            return false;
        };
        let state = slot.states[index] & !SETUP_BIT;
        if state == 1 || state == 4 {
            return true;
        }
        let Some(list) = slot.sub_objects.get(index) else {
            return false;
        };
        if list.is_empty() {
            return false;
        }
        for &sprite_index in list {
            let Some(sprite) = slot.sprites.get(sprite_index) else {
                continue;
            };
            if sprite.node.play_state == 4 || sprite.node.play_state == 0 {
                continue;
            }
            if sprite.node.marker {
                continue;
            }
            return true;
        }
        false
    }
}

/// One registry row: gag type id, asset name, and the handle once loaded.
pub struct GagTypeEntry {
    pub id: u16,
    pub name: Vec<u8>,
    pub handle: Option<u16>,
}

/// Maps gag type ids to lazily loaded gag packs; switching types disposes
/// the previously active pack.
pub struct GagRegistry {
    entries: Vec<GagTypeEntry>,
    active_type: Option<u16>,
    engine: AdsEngine,
}

impl GagRegistry {
    /// A registry with no entries; `init` replaces it with the derived or
    /// table-backed one once the pack's record list is available.
    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            active_type: None,
            engine: AdsEngine::new(),
        }
    }

    /// Loads the registry from the injected section when the pack provides
    /// one and derives it from the pack's record list otherwise.
    pub fn from_tables_or_derive(
        tables: &Tables,
        source: &dyn AssetSource,
    ) -> Result<Self, Error> {
        if tables.section(TAG_ADS_REGISTRY).is_some() {
            Self::from_tables(tables)
        } else {
            Self::derive(source)
        }
    }

    /// Builds the registry from the pack's record list: gag ids are the
    /// 1-based alphabetical rank of each `.ADS` record name (0 means no
    /// gag; 0xFF stays the reserved bare-scene-change id), so ids depend
    /// only on the sorted name set, never on archive layout or insertion
    /// order. Ranks that would reach the reserved id are rejected.
    pub fn derive(source: &dyn AssetSource) -> Result<Self, Error> {
        let mut names: Vec<String> = source
            .list()
            .into_iter()
            .filter(|name| {
                let bytes = name.as_bytes();
                bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".ADS")
            })
            .collect();
        names.sort_by(|a, b| {
            a.as_bytes()
                .iter()
                .map(u8::to_ascii_uppercase)
                .cmp(b.as_bytes().iter().map(u8::to_ascii_uppercase))
        });
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        if names.len() > 0xFE {
            return Err(Error::InvalidInput);
        }
        let entries = names
            .into_iter()
            .enumerate()
            .map(|(index, name)| GagTypeEntry {
                id: index as u16 + 1,
                name: name.into_bytes(),
                handle: None,
            })
            .collect();
        Ok(Self {
            entries,
            active_type: None,
            engine: AdsEngine::new(),
        })
    }

    /// Decodes the registry section: a count, then 15-byte entries (id +
    /// NUL-padded name).
    pub fn from_tables(tables: &Tables) -> Result<Self, Error> {
        let data = tables.section(TAG_ADS_REGISTRY).ok_or(Error::InvalidTables)?;
        if data.len() < 2 {
            return Err(Error::InvalidTables);
        }
        let count = u16::from_le_bytes([data[0], data[1]]) as usize;
        if data.len() != 2 + count * 15 {
            return Err(Error::InvalidTables);
        }
        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            let base = 2 + index * 15;
            let id = u16::from_le_bytes([data[base], data[base + 1]]);
            let raw_name = &data[base + 2..base + 15];
            let end = raw_name.iter().position(|&byte| byte == 0).unwrap_or(13);
            entries.push(GagTypeEntry {
                id,
                name: raw_name[..end].to_vec(),
                handle: None,
            });
        }
        Ok(Self {
            entries,
            active_type: None,
            engine: AdsEngine::new(),
        })
    }

    pub fn entries(&self) -> &[GagTypeEntry] {
        &self.entries
    }

    pub fn engine(&self) -> &AdsEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut AdsEngine {
        &mut self.engine
    }

    fn active_entry(&self) -> Option<&GagTypeEntry> {
        let id = self.active_type?;
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn active_handle(&self) -> Option<u16> {
        self.active_entry().and_then(|entry| entry.handle)
    }

    pub fn active_name(&self) -> Option<&[u8]> {
        self.active_entry().map(|entry| entry.name.as_slice())
    }

    /// Loads the type's pack on first use and makes it active, disposing
    /// any other active type.
    pub fn resolve(&mut self, type_id: u8, source: &dyn AssetSource) -> Option<u16> {
        let type_key = u16::from(type_id);
        if self.active_type != Some(type_key) {
            if let Some(previous) = self.active_type.take() {
                self.dispose_type(previous);
            }
        }
        let index = self
            .entries
            .iter()
            .position(|entry| entry.id == type_key)?;
        if self.entries[index].handle.is_none() {
            let name = self.entries[index].name.clone();
            let handle = self.engine.load(source, &name)?;
            self.entries[index].handle = Some(handle);
        }
        self.active_type = Some(type_key);
        self.entries[index].handle
    }

    pub fn dispose_type(&mut self, type_id: u16) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == type_id) {
            if let Some(handle) = entry.handle.take() {
                self.engine.dispose(handle);
            }
        }
        if self.active_type == Some(type_id) {
            self.active_type = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::AssetSource;
    use crate::ttm::Layer;
    use crate::dirty::Rect;
        use crate::render::BlitFlags;
    use antics_assets::bmp::Frame;
    use antics_assets::archive::Archive;
    use antics_assets::bmp::BitmapSet;
    use crate::palette::Palette;

    struct ArchiveSource<'a>(&'a Archive);
    impl AssetSource for ArchiveSource<'_> {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0.get(name).map(|record| record.payload.as_slice())
        }
        fn list(&self) -> Vec<String> {
            self.0
                .records
                .iter()
                .map(|record| record.name.clone())
                .collect()
        }
    }

    fn corpus_archive() -> Archive {
        let map = crate::corpus::read("RESOURCE.MAP");
        let data = crate::corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    #[derive(Default)]
    struct NullHost;
    impl TtmHost for NullHost {
        fn load_bitmap(&mut self, _name: &[u8]) -> Option<BitmapSet> {
            Some(BitmapSet {
                frames: vec![Frame {
                    width: 1,
                    height: 1,
                    pixels: vec![0],
                }],
                overlay: None,
            })
        }
        fn load_palette(&mut self, _name: &[u8]) -> Option<Palette> {
            Some(crate::palette::ZERO)
        }
        fn load_backdrop(&mut self, _name: &[u8]) -> bool {
            true
        }
        fn copy_layers(&mut self, _rect: Rect, _source: Layer, _dest: Layer) {}
        fn blit_frame(
            &mut self,
            _frame: &Frame,
            _x: i32,
            _y: i32,
            _flags: BlitFlags,
        ) -> Option<Rect> {
            None
        }
    }

    fn item(word0: u16, payload: &[u16]) -> AdsItem {
        AdsItem {
            word0,
            payload: payload.to_vec(),
        }
    }

    fn synthetic_slot() -> GagSlot {
        let mut slot = GagSlot {
            objects: ObjectRegistry::new(),
            sprites: vec![GagSprite::new(1, 1, 0), GagSprite::new(1, 2, 0)],
            order: vec![0, 1],
            labels: Vec::new(),
            raw_sequences: vec![
                (
                    1,
                    vec![
                        item(0x2005, &[1, 1, 0, 1]),
                        item(0x3010, &[]),
                        item(0x2005, &[1, 2, 0, 2]),
                        item(0x2010, &[1, 1, 0]),
                        item(0x30FF, &[]),
                        item(0x2005, &[1, 1, 0, 1]),
                        item(0xF010, &[0xFFFF]),
                    ],
                ),
                (
                    2,
                    vec![
                        item(0x1330, &[1, 2]),
                        item(0x2005, &[1, 1, 0, 1]),
                        item(0x1510, &[]),
                        item(0xF010, &[0xFFFF]),
                    ],
                ),
            ],
            sequences: Vec::new(),
            states: Vec::new(),
            override_entries: Vec::new(),
            overrides: Vec::new(),
            sub_objects: Vec::new(),
            built: false,
        };
        slot.build();
        slot
    }

    #[test]
    fn sequence_table_builds_identity_lists_and_setup_states() {
        let slot = synthetic_slot();
        assert_eq!(slot.sequences.len(), 2);
        assert_eq!(slot.states, vec![8, 8]);
        assert_eq!(slot.sub_objects[0], vec![0, 1]);
        assert_eq!(slot.sub_objects[1], vec![0]);
        assert_eq!(slot.sequences[1].close[0], Some(2));
    }

    #[test]
    fn predicate_chain_uses_then_as_or_and_section_end_as_and() {
        let items = vec![
            item(0x1350, &[1, 1]),
            item(0x1430, &[]),
            item(0x1350, &[1, 2]),
            item(0x2005, &[1, 1, 0, 1]),
        ];
        let mut slot = synthetic_slot();
        slot.sequences[0].items = items;
        slot.sequences[0].close = compute_closes(&slot.sequences[0].items);
        let runner = Runner {
            sequences: &slot.sequences,
            sprites: &mut slot.sprites,
            order: &mut slot.order,
            states: &mut slot.states,
            override_entries: &mut slot.override_entries,
            overrides: &mut slot.overrides,
            global: 0,
            channels: [0; 2],
        };
        let (region, result) = runner.eval_chain(0, &slot.sequences[0].items, 0).unwrap();
        assert_eq!(region, 3);
        assert!(!result);
        drop(runner);
        // One sprite retired -> the `then` chain is true.
        slot.sprites[0].node.play_state = 4;
        let runner = Runner {
            sequences: &slot.sequences,
            sprites: &mut slot.sprites,
            order: &mut slot.order,
            states: &mut slot.states,
            override_entries: &mut slot.override_entries,
            overrides: &mut slot.overrides,
            global: 0,
            channels: [0; 2],
        };
        let (_, result) = runner.eval_chain(0, &slot.sequences[0].items, 0).unwrap();
        assert!(result);
    }

    #[test]
    fn setter_b_ignores_uninitialized_state_and_tick_draws_armed_sequence() {
        let mut engine = AdsEngine::new();
        let slot = synthetic_slot();
        // Use a slot without a real TTM object; tick only runs scripts and
        // retires the missing-object sprites.
        engine.slots[0] = Some(slot);
        engine.active_slot = Some(0);
        assert!(engine.set_state_b(1, 1));
        assert_eq!(engine.sequence_state(1), Some(8));
        assert!(engine.arm(1));
        assert_eq!(engine.sequence_state(1), Some(11));
        let mut rng = Rng::new();
        let mut host = NullHost;
        engine.tick(&mut host, &mut rng, 0);
        assert_eq!(engine.sequence_state(1), Some(2));
    }

    #[test]
    fn done_checks_terminal_state_and_live_sprites() {
        let mut engine = AdsEngine::new();
        engine.slots[0] = Some(synthetic_slot());
        engine.active_slot = Some(0);
        assert!(!engine.done(1));
        engine.slots[0].as_mut().unwrap().states[0] = 1;
        assert!(engine.done(1));
        engine.slots[0].as_mut().unwrap().states[0] = 0;
        // No live sprite pending => done; active sprite blocks completion.
        engine.slots[0].as_mut().unwrap().sprites[0].node.play_state = 1;
        assert!(engine.done(1));
        engine.slots[0].as_mut().unwrap().sprites[0].node.marker = true;
        assert!(!engine.done(1));
    }

    #[test]
    fn active_sequence_labels_follow_the_running_state() {
        let mut slot = synthetic_slot();
        slot.labels = vec![b"ONE".to_vec(), b"TWO".to_vec()];
        let mut engine = AdsEngine::new();
        engine.slots[0] = Some(slot);
        engine.active_slot = Some(0);
        assert_eq!(engine.active_sequence_labels().count(), 0);
        {
            let slot = engine.slots[0].as_mut().unwrap();
            slot.states[0] = SETUP_BIT | 1;
            slot.states[1] = 2;
        }
        assert_eq!(
            engine.active_sequence_labels().collect::<Vec<_>>(),
            vec![&b"ONE"[..]]
        );
        engine.slots[0].as_mut().unwrap().states[1] = SETUP_BIT | 1;
        assert_eq!(
            engine.active_sequence_labels().collect::<Vec<_>>(),
            vec![&b"ONE"[..], &b"TWO"[..]]
        );
    }

    #[test]
    fn active_object_names_only_include_objects_with_live_sprites() {
        let mut slot = synthetic_slot();
        slot.objects = ObjectRegistry::new();
        for (key, name) in [
            (1, &b"ONE.TTM"[..]),
            (2, &b"TWO.TTM"[..]),
            (3, &b"THREE.TTM"[..]),
            (4, &b"FOUR.TTM"[..]),
            (5, &b"FIVE.TTM"[..]),
        ] {
            slot.objects
                .push(TtmObject::from_pages(key, name, 0, Vec::new()));
        }
        slot.sprites = vec![
            GagSprite::new(1, 0, 0),
            GagSprite::new(2, 0, 0),
            GagSprite::new(3, 0, 0),
            GagSprite::new(5, 0, 0),
        ];
        slot.order = (0..slot.sprites.len()).collect();
        slot.sprites[0].node.play_state = 1;
        slot.sprites[1].node.play_state = 4;
        slot.sprites[2].node.node_type = 6;
        slot.sprites[2].node.play_state = 5;
        slot.sprites[3].node.node_type = 5;
        slot.sprites[3].node.play_state = 3;
        let mut engine = AdsEngine::new();
        engine.slots[0] = Some(slot);
        engine.active_slot = Some(0);
        assert_eq!(
            engine.active_object_names().collect::<Vec<_>>(),
            vec![&b"ONE.TTM"[..], &b"FIVE.TTM"[..]]
        );
    }

    #[test]
    fn derived_registry_maps_ranked_ids_and_lazy_loads() {
        let archive = corpus_archive();
        let source = ArchiveSource(&archive);
        let mut registry = GagRegistry::derive(&source).unwrap();
        assert_eq!(registry.entries().len(), 10);
        assert!(registry
            .entries()
            .iter()
            .any(|entry| entry.id == 3 && entry.name.as_slice() == b"FISHING.ADS"));
        let handle = registry.resolve(3, &source).expect("FISHING.ADS loads");
        assert!(registry.engine_mut().select(handle));
        assert_eq!(registry.engine().sprites().len(), 63);
        // Type switch disposes the previous payload before loading the next.
        let _ = registry.resolve(8, &source).expect("SUZY.ADS loads");
        assert_eq!(registry.active_handle(), Some(1));
    }

    #[test]
    fn injected_registry_section_overrides_the_derived_one() {
        let archive = corpus_archive();
        let source = ArchiveSource(&archive);
        let mut tables = Tables::with_blob(None).unwrap();
        let mut section = 1u16.to_le_bytes().to_vec();
        section.extend_from_slice(&200u16.to_le_bytes());
        section.extend_from_slice(b"CUSTOM.ADS");
        section.extend_from_slice(&[0; 3]);
        tables.set_section(TAG_ADS_REGISTRY, section);
        let registry = GagRegistry::from_tables_or_derive(&tables, &source).unwrap();
        assert_eq!(registry.entries().len(), 1);
        assert_eq!(registry.entries()[0].id, 200);
        assert_eq!(registry.entries()[0].name, b"CUSTOM.ADS");

        let derived =
            GagRegistry::from_tables_or_derive(&Tables::with_blob(None).unwrap(), &source)
                .unwrap();
        assert_eq!(derived.entries().len(), 10);
        assert_eq!(derived.entries()[0].id, 1);
        assert_eq!(derived.entries()[0].name, b"ACTIVITY.ADS");
        assert_eq!(derived.entries()[2].name, b"FISHING.ADS");
    }

    #[test]
    fn real_fishing_scripts_arm_run_and_retire() {
        let archive = corpus_archive();
        let source = ArchiveSource(&archive);
        let mut registry = GagRegistry::derive(&source).unwrap();
        let handle = registry.resolve(3, &source).unwrap();
        let engine = registry.engine_mut();
        assert!(engine.select(handle));
        assert!(engine.arm(1));
        let mut host = NullHost;
        let mut rng = Rng::new();
        let mut frame = 0u32;
        let mut finished = false;
        for _ in 0..5_000 {
            engine.tick(&mut host, &mut rng, frame);
            frame = frame.wrapping_add(1);
            if !engine.done(1) {
                finished = true;
                break;
            }
        }
        assert!(finished, "FISHING sequence completes");
        assert_eq!(engine.sequence_state(1), Some(2));
    }

    fn eval_predicate(
        slot: &mut GagSlot,
        opcode: u16,
        payload: &[u16],
        global: u16,
        channels: [u16; 2],
        entries: u16,
    ) -> bool {
        slot.override_entries[0] = entries;
        let item = item(opcode, payload);
        let runner = Runner {
            sequences: &slot.sequences,
            sprites: &mut slot.sprites,
            order: &mut slot.order,
            states: &mut slot.states,
            override_entries: &mut slot.override_entries,
            overrides: &mut slot.overrides,
            global,
            channels,
        };
        runner.eval_predicate(0, &item)
    }

    fn run_items(slot: &mut GagSlot, items: Vec<AdsItem>, frame: u32) {
        slot.sequences[0].items = items;
        slot.sequences[0].close = compute_closes(&slot.sequences[0].items);
        let end = slot.sequences[0].items.len();
        let mut rng = Rng::new();
        let seqs = &slot.sequences;
        let mut runner = Runner {
            sequences: seqs,
            sprites: &mut slot.sprites,
            order: &mut slot.order,
            states: &mut slot.states,
            override_entries: &mut slot.override_entries,
            overrides: &mut slot.overrides,
            global: 0,
            channels: [0; 2],
        };
        let _ = runner.exec_range(0, 0, end, &mut rng, frame);
    }

    #[test]
    fn predicates_cover_absent_and_present_sprite_relations() {
        let mut slot = synthetic_slot();
        let key = [1u16, 1u16];
        let absent = [1u16, 99u16];
        for (opcode, ty, loops, present, missing) in [
            (0x1010u16, 5u8, 0i32, true, false),
            (0x1010, 4, 0, false, false),
            (0x1020, 5, 0, false, true),
            (0x1020, 4, 0, true, true),
            (0x1030, 1, 0, true, true),
            (0x1030, 1, 2, false, true),
            (0x1040, 1, 0, false, false),
            (0x1040, 1, 2, true, false),
            (0x1050, 4, 0, true, false),
            (0x1050, 1, 0, false, false),
            (0x1060, 4, 0, true, true),
            (0x1060, 0, 0, true, true),
            (0x1060, 5, 0, false, true),
            (0x1060, 1, 0, false, true),
            (0x1070, 1, 0, true, false),
            (0x1070, 2, 0, true, false),
            (0x1070, 3, 0, true, false),
            (0x1070, 5, 0, false, false),
        ] {
            slot.sprites[0].node.play_state = ty;
            slot.sprites[0].loop_counter = loops;
            assert_eq!(
                eval_predicate(&mut slot, opcode, &key, 0, [0; 2], 0),
                present,
                "opcode {opcode:#06x} type {ty} loops {loops}"
            );
            assert_eq!(
                eval_predicate(&mut slot, opcode, &absent, 0, [0; 2], 0),
                missing,
                "opcode {opcode:#06x} absent"
            );
        }
    }

    #[test]
    fn compare_predicates_use_signed_global_unsigned_channels_and_entries() {
        let mut slot = synthetic_slot();
        assert!(eval_predicate(&mut slot, 0x1380, &[5], 5, [0; 2], 0));
        assert!(eval_predicate(&mut slot, 0x1380, &[0xFFFB], (-5i16) as u16, [0; 2], 0));
        assert!(eval_predicate(&mut slot, 0x1390, &[0xFFFB], 0, [0; 2], 0));
        assert!(eval_predicate(&mut slot, 0x13A0, &[7], 0, [7, 0], 0));
        assert!(eval_predicate(&mut slot, 0x13A1, &[8], 0, [7, 8], 0));
        assert!(!eval_predicate(&mut slot, 0x13A1, &[7], 0, [7, 8], 0));
        assert!(eval_predicate(&mut slot, 0x13B0, &[7], 0, [7, 0], 0));
        assert!(eval_predicate(&mut slot, 0x13B1, &[0], 0, [7, 0], 0));
        assert!(eval_predicate(&mut slot, 0x13C0, &[4], 0, [4, 9], 0));
        assert!(eval_predicate(&mut slot, 0x13C1, &[9], 0, [4, 9], 0));
        assert!(!eval_predicate(&mut slot, 0x13C1, &[4], 0, [4, 9], 0));
        assert!(eval_predicate(&mut slot, 0x1080, &[2], 0, [0; 2], 2));
        assert!(!eval_predicate(&mut slot, 0x1080, &[2], 0, [0; 2], 3));
    }

    #[test]
    fn arm_set_state_and_sequence_control_opcodes_follow_the_state_machine() {
        let mut engine = AdsEngine::new();
        engine.slots[0] = Some(synthetic_slot());
        engine.active_slot = Some(0);
        assert!(engine.set_state_b(2, 5));
        assert_eq!(engine.sequence_state(2), Some(8));
        assert!(engine.set_state_a(1, 3));
        assert_eq!(engine.sequence_state(1), Some(11));
        assert!(engine.set_state_b(1, 5));
        assert_eq!(engine.sequence_state(1), Some(5));
        assert!(engine.arm(1));
        assert_eq!(engine.sequence_state(1), Some(3));
        let mut rng = Rng::new();
        let mut host = NullHost;
        engine.tick(&mut host, &mut rng, 0);
        assert_eq!(engine.sequence_state(1), Some(2));

        let mut slot = synthetic_slot();
        run_items(&mut slot, vec![item(0xF000, &[])], 0);
        assert_eq!(slot.states[0], 2);
        run_items(&mut slot, vec![item(0xF010, &[0xFFFF])], 0);
        assert_eq!(slot.states[0], 2);
        run_items(&mut slot, vec![item(0xF200, &[2])], 0);
        assert_eq!(slot.states[1] & !SETUP_BIT, 4);
        run_items(&mut slot, vec![item(0xF210, &[2])], 0);
        assert_eq!(slot.states[1] & !SETUP_BIT, 3);
    }

    #[test]
    fn sprite_ops_apply_modes_restore_reset_inactive_kill_and_z_order() {
        let mut slot = synthetic_slot();
        run_items(&mut slot, vec![item(0x2005, &[1, 1, 0, 1])], 10);
        assert_eq!(slot.sprites[0].node.play_state, 1);
        assert_eq!(slot.sprites[0].loop_counter, 1);

        run_items(&mut slot, vec![item(0x2005, &[1, 1, 3, 1])], 10);
        assert_eq!(slot.sprites[0].node.play_state, 2);
        assert_eq!(slot.sprites[0].node.countdown, 2);
        assert_eq!(slot.sprites[0].loop_counter, 2);

        run_items(&mut slot, vec![item(0x2005, &[1, 1, 0xFFFC, 1])], 10);
        assert_eq!(slot.sprites[0].node.play_state, 3);
        assert_eq!(slot.sprites[0].node.retire_deadline, 14);
        assert_eq!(slot.sprites[0].loop_counter, 3);

        slot.sprites[0].node.current_page = 7;
        slot.sprites[0].node.base_page = 2;
        run_items(&mut slot, vec![item(0x2000, &[1, 1, 0, 1])], 10);
        assert_eq!(slot.sprites[0].node.current_page, 2);
        assert_eq!(slot.sprites[0].node.play_state, 1);

        run_items(&mut slot, vec![item(0x2010, &[1, 1, 0])], 10);
        assert_eq!(slot.sprites[0].node.play_state, 0);
        run_items(&mut slot, vec![item(0x2015, &[1, 1, 0])], 10);
        assert_eq!(slot.sprites[0].node.play_state, 5);
        run_items(&mut slot, vec![item(0x2020, &[1, 1, 0])], 10);
        assert_eq!(slot.sprites[0].node.play_state, 0);
        assert_eq!(slot.sprites[0].loop_counter, 0);

        run_items(&mut slot, vec![item(0x4000, &[1, 1])], 10);
        assert_eq!(slot.order, vec![1, 0]);
        run_items(&mut slot, vec![item(0x4010, &[1, 1])], 10);
        assert_eq!(slot.order, vec![0, 1]);
    }

    #[test]
    fn gag_tick_retires_state_three_sprites_only_on_a_live_deadline() {
        let mut engine = AdsEngine::new();
        let mut slot = synthetic_slot();
        // Type-5 sprites without an object skip the missing-object retirement,
        // so the retire-deadline check is the only one that can fire.
        slot.sprites.push(GagSprite::new(1, 3, 0));
        slot.sprites.push(GagSprite::new(1, 4, 0));
        slot.order.push(2);
        slot.order.push(3);
        for sprite in &mut slot.sprites[2..] {
            sprite.node.node_type = 5;
            sprite.node.play_state = 3;
        }
        slot.sprites[3].node.retire_deadline = 2;
        engine.slots[0] = Some(slot);
        engine.active_slot = Some(0);
        let mut rng = Rng::new();
        let mut host = NullHost;
        engine.tick(&mut host, &mut rng, 5);
        assert_eq!(engine.sprites()[2].node.play_state, 3);
        assert_eq!(engine.sprites()[3].node.play_state, 4);
    }

    #[test]
    fn weighted_chance_picks_the_roll_landing_option_and_skips_null() {
        let mut slot = synthetic_slot();
        let option = vec![
            item(0x3010, &[]),
            item(0x2005, &[1, 1, 0, 5]),
            item(0x3020, &[0]),
            item(0x30FF, &[]),
        ];
        run_items(&mut slot, option.clone(), 0);
        assert_eq!(slot.sprites[0].node.play_state, 1);

        let null_only = vec![
            item(0x3010, &[]),
            item(0x3020, &[5]),
            item(0x2005, &[1, 1, 0, 0]),
            item(0x30FF, &[]),
        ];
        let mut slot2 = synthetic_slot();
        run_items(&mut slot2, null_only, 0);
        assert_eq!(slot2.sprites[0].node.play_state, 0);

        let zero_total = vec![
            item(0x3010, &[]),
            item(0x2005, &[1, 1, 0, 0]),
            item(0x30FF, &[]),
            item(0x2005, &[1, 2, 0, 1]),
        ];
        let mut slot3 = synthetic_slot();
        run_items(&mut slot3, zero_total, 0);
        assert_eq!(slot3.sprites[0].node.play_state, 0);
        assert_eq!(slot3.sprites[1].node.play_state, 1);
    }

    #[test]
    fn guard_overrides_execute_region_and_clear_when_predicate_fails() {
        let mut slot = synthetic_slot();
        slot.sprites[0].node.play_state = 4;
        let guard = vec![
            item(0x1050, &[1, 1]),
            item(0x2005, &[1, 2, 0, 1]),
            item(0x1520, &[]),
        ];
        run_items(&mut slot, guard.clone(), 0);
        assert_eq!(slot.override_entries[0], 1);
        assert_eq!(slot.overrides[0], Some(0));
        assert_eq!(slot.sprites[1].node.play_state, 1);

        slot.sprites[0].node.play_state = 1;
        run_items(&mut slot, guard, 0);
        assert_eq!(slot.override_entries[0], 0);
        assert_eq!(slot.overrides[0], None);
    }

}
