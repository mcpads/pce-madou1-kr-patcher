//! Catalog of the 22 text regions inside `dungeon_12B1.bin`.
//!
//! Mirrors `madou1pce_scriptdump.cpp`'s `RegionInfo(...)` constructors and
//! the 22 `readPointerTable(...)` calls in `main()`. Constants are kept as
//! 32-bit so byte ranges into a 0x34000 B file fit comfortably.
//!
//! The dungeon binary is logically split into 8 KiB pages. The pointer
//! table for every region sits in a shared "header" page at file offset
//! 0x16000 (`SCRIPT_PAGE_BASE_OFFSET`). Each region's payload then lives at
//! either 0x18000 or 0x1C000 — the page that gets bank-swapped in when the
//! region is active.
//!
//! Pointer values stored in a region's table are CPU-bus addresses
//! relative to `pointer_base`. A pointer P resolves to a file offset of
//! `section_base + (P - pointer_base)`.

/// Base file offset of the shared "pointer table" page.
pub const SCRIPT_PAGE_BASE_OFFSET: u32 = 0x16000;

/// Page size (8 KiB) used for region payload mapping. Not strictly required
/// for parsing — entries can extend past it if necessary — but useful as a
/// sanity-check upper bound.
pub const REGION_PAGE_SIZE: u32 = 0x8000;

/// Static metadata for a single text region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionMeta {
    /// Region index 0..=21.
    pub id: u8,
    /// Human-readable label (mirrors the `addComment(...)` strings in the
    /// reference C++ tool).
    pub label: &'static str,
    /// File offset of the pointer table (low-byte array starts here; the
    /// matching high-byte array starts at `pointer_table_offset + count`).
    pub pointer_table_offset: u32,
    /// Number of pointer entries in the table.
    pub count: u16,
    /// File offset where the payload page is mapped in the dungeon binary.
    /// Pointer values target this offset minus `pointer_base`.
    pub section_base: u32,
    /// The CPU-bus base that pointer values are relative to (always 0x8000
    /// for marubatsu — payload pages live at MPR-mapped slot 4 = 0x8000).
    pub pointer_base: u16,
}

impl RegionMeta {
    /// Resolve a pointer value (as read from the table) to a file offset
    /// inside the dungeon binary.
    pub fn resolve(&self, ptr: u16) -> u32 {
        // Pointers are CPU bus addresses; subtract pointer_base to get the
        // offset within the page, then add section_base to land in the file.
        // Use i64 to avoid silent wrap if the table is malformed.
        let v = ptr as i64 - self.pointer_base as i64 + self.section_base as i64;
        v as u32
    }
}

/// One CPU-bus offset added to `SCRIPT_PAGE_BASE_OFFSET` to derive
/// `pointer_table_offset`. Kept here so the literal table mirrors the
/// `readPointerTable` call sequence verbatim.
const fn ptr_off(rel: u32) -> u32 {
    SCRIPT_PAGE_BASE_OFFSET + rel
}

/// All 22 regions, in the same order as `madou1pce_scriptdump.cpp::main()`.
pub const REGIONS: [RegionMeta; 22] = [
    RegionMeta {
        id: 0,
        label: "General script region 0",
        pointer_table_offset: ptr_off(0x2E3),
        count: 189,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 1,
        label: "General script region 1",
        pointer_table_offset: ptr_off(0x4B1),
        count: 109,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 2,
        label: "General script region 2",
        pointer_table_offset: ptr_off(0x58B),
        count: 148,
        section_base: 0x1C000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 3,
        label: "Shop messages",
        pointer_table_offset: ptr_off(0x45D),
        count: 42,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 4,
        label: "Messages for enemy strength compared to Arle's level",
        pointer_table_offset: ptr_off(0x1365),
        count: 5,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 5,
        label: "Enemy HP messages",
        pointer_table_offset: ptr_off(0x136F),
        count: 17,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 6,
        label: "Arle HP messages",
        pointer_table_offset: ptr_off(0x1391),
        count: 17,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 7,
        label: "Arle MP messages",
        pointer_table_offset: ptr_off(0x13B3),
        count: 8,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 8,
        label: "Arle HP restoration messages",
        pointer_table_offset: ptr_off(0x1456),
        count: 8,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 9,
        label: "Arle MP restoration messages",
        pointer_table_offset: ptr_off(0x14F3),
        count: 8,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 10,
        label: "Arle HP+MP restoration messages",
        pointer_table_offset: ptr_off(0x15AB),
        count: 8,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 11,
        label: "Arle damage taken messages",
        pointer_table_offset: ptr_off(0x166D),
        count: 16,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 12,
        label: "Random messages for using Megaphone item",
        pointer_table_offset: ptr_off(0x179F),
        count: 4,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 13,
        label: "Messages for random effects of Colored Pencils item",
        pointer_table_offset: ptr_off(0x17E7),
        count: 5,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 14,
        label: "Random colors for Colored Pencils item",
        pointer_table_offset: ptr_off(0x17F1),
        count: 5,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 15,
        label: "Item names",
        pointer_table_offset: ptr_off(0x17FB),
        count: 68,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 16,
        label: "Spell names",
        pointer_table_offset: ptr_off(0x1AB8),
        count: 15,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 17,
        label: "Menu labels",
        pointer_table_offset: ptr_off(0x1B75),
        count: 16,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 18,
        label: "Monster names",
        pointer_table_offset: ptr_off(0x1CE6),
        count: 32,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 19,
        label: "Spell descriptions",
        pointer_table_offset: ptr_off(0x1CCA),
        count: 14,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 20,
        label: "Item descriptions",
        pointer_table_offset: ptr_off(0x1C42),
        count: 68,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
    RegionMeta {
        id: 21,
        label: "Enemy damage taken messages",
        pointer_table_offset: ptr_off(0x4FB6),
        count: 8,
        section_base: 0x18000,
        pointer_base: 0x8000,
    },
];

/// Lookup region metadata by ID.
pub fn region_meta(id: u8) -> Option<&'static RegionMeta> {
    REGIONS.iter().find(|r| r.id == id)
}

/// Symbolic op-code constants. The reference tool gave each byte 0x00..=0x32
/// either a name or a placeholder; we keep parity. Byte values >= 0x33 are
/// not opcodes — they are Shift-JIS lead-bytes and are tokenized as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
#[allow(non_camel_case_types)]
pub enum ScriptOp {
    LeftBox = 0x00,
    RightBox = 0x01,
    CenterBox = 0x02,
    Br = 0x03,
    Delay = 0x04,
    Wait = 0x05,
    ClearAndClose = 0x06,
    Clear = 0x07,
    ClearGotoLine2 = 0x08,
    YesnoPrompt = 0x09,
    End = 0x0A,
    Enemy = 0x0B,
    Item1 = 0x0C,
    Item2 = 0x0D,
    Spell = 0x0E,
    MenuLabelMessage = 0x0F,
    PlayerGold = 0x10,
    Gold = 0x11,
    EnemyToughnessMessage = 0x12,
    PlayerDamagedMessage = 0x13,
    PlayerHpMessage = 0x14,
    PlayerMpMessage = 0x15,
    EnemyDamagedMessage = 0x16,
    EnemyHpMessage = 0x17,
    DungeonFloorLabel = 0x18,
    HpRecoveryMessage = 0x19,
    MpRecoveryMessage = 0x1A,
    HpMpRecoveryMessage = 0x1B,
    MegaphoneEffectMessage = 0x1C,
    Color = 0x1D,
    ColoredPencilEffectMessage = 0x1E,
    ItemDescription = 0x1F,
    SpellDescription = 0x20,
    Op21 = 0x21,
    Item3 = 0x22,
    Op23 = 0x23,
    Op24 = 0x24,
    Op25 = 0x25,
    Op26 = 0x26,
    Op27 = 0x27,
    Op28 = 0x28,
    Op29 = 0x29,
    Op2A = 0x2A,
    Op2B = 0x2B,
    Jump = 0x2C,
    WaitForVoice = 0x2D,
    Op2E = 0x2E,
    Op2F = 0x2F,
    Op30 = 0x30,
    Op31 = 0x31,
    Op32 = 0x32,
}

/// Highest byte value treated as an op-code. Values strictly above this are
/// Shift-JIS text. Mirrors the C++ reference: every byte 0x00..=0x32 has a
/// `ThingyTable` entry, and in `outputScriptContent()` bytes >= 0x80 are
/// taken as SJIS lead-bytes. Bytes in 0x33..=0x7F never legally appear.
pub const MAX_OP_BYTE: u8 = 0x32;

/// Number of inline parameter bytes that follow an op-code, mirroring
/// `numOpParamWords()` in the reference. The C++ tool calls `readu8()` once
/// per "word" (despite the name), so a return value of `1` means one extra
/// byte and `2` means two extra bytes.
pub fn op_arity(op: u8) -> u8 {
    match op {
        0x04           // delay
        | 0x25..=0x2B  // op25..op2B
        | 0x30         // op30
        | 0x32 => 1,   // op32
        0x2C           // jump
        | 0x31 => 2,   // op31
        _ => 0,
    }
}

/// Stable, machine-readable name for an op-code byte. Mirrors
/// `madou1pce_ops.tbl`. Used by JSON output.
pub fn op_name(op: u8) -> Option<&'static str> {
    Some(match op {
        0x00 => "leftbox",
        0x01 => "rightbox",
        0x02 => "centerbox",
        0x03 => "br",
        0x04 => "delay",
        0x05 => "wait",
        0x06 => "clear_and_close",
        0x07 => "clear",
        0x08 => "clear_goto_line2",
        0x09 => "yesno_prompt",
        0x0A => "end",
        0x0B => "enemy",
        0x0C => "item1",
        0x0D => "item2",
        0x0E => "spell",
        0x0F => "menu_label_message",
        0x10 => "player_gold",
        0x11 => "gold",
        0x12 => "enemy_toughness_message",
        0x13 => "player_damaged_message",
        0x14 => "player_hp_message",
        0x15 => "player_mp_message",
        0x16 => "enemy_damaged_message",
        0x17 => "enemy_hp_message",
        0x18 => "dungeon_floor_label",
        0x19 => "hp_recovery_message",
        0x1A => "mp_recovery_message",
        0x1B => "hpmp_recovery_message",
        0x1C => "megaphone_effect_message",
        0x1D => "color",
        0x1E => "colored_pencil_effect_message",
        0x1F => "item_description",
        0x20 => "spell_description",
        0x21 => "op21",
        0x22 => "item3",
        0x23 => "op23",
        0x24 => "op24",
        0x25 => "op25",
        0x26 => "op26",
        0x27 => "op27",
        0x28 => "op28",
        0x29 => "op29",
        0x2A => "op2A",
        0x2B => "op2B",
        0x2C => "jump",
        0x2D => "wait_for_voice",
        0x2E => "op2E",
        0x2F => "op2F",
        0x30 => "op30",
        0x31 => "op31",
        0x32 => "op32",
        _ => return None,
    })
}

/// Returns true if the op-code terminates an entry. The reference tool
/// uses `op_end == 0x0A` as the only terminator.
pub fn op_is_terminator(op: u8) -> bool {
    op == 0x0A
}

#[cfg(test)]
#[path = "region_tests.rs"]
mod tests;
