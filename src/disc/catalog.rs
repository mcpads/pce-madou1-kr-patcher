//! Catalog of base sector binaries for Madou Monogatari I (PC-Engine CD).
//!
//! Logical LBAs taken from `madou1pcetools/madou1pce/base/` filenames and
//! verified against `madou1_notes` (sector × 0x800 byte offsets).

#[derive(Debug, Clone, Copy)]
pub struct BaseFile {
    /// Output filename (matches the madou1pcetools `base/` convention).
    pub name: &'static str,
    /// Logical LBA on the data track (game-relative sector number).
    pub lba: u32,
    /// Number of sectors to read.
    pub sectors: u32,
}

impl BaseFile {
    /// User-data byte length (`sectors * 2048`).
    pub fn size(&self) -> u32 {
        self.sectors * super::sector::USER_DATA_SIZE as u32
    }
}

/// 11 top-level sector binaries the English patch project's `base/` directory
/// extracts from Track 02. Sub-page slices (e.g. `dungeon_12B1_2000.bin`) are
/// derivative views into these and are not part of disc extraction.
pub const BASE_FILES: &[BaseFile] = &[
    // Boot loaders.
    BaseFile {
        name: "boot_11.bin",
        lba: 0x0011,
        sectors: 2,
    },
    BaseFile {
        name: "boot2_1121.bin",
        lba: 0x1121,
        sectors: 3,
    },
    // Cutscene blobs (madou1_notes: intro/preboss/ending).
    BaseFile {
        name: "cutscene0_121.bin",
        lba: 0x0121,
        sectors: 0x2EC,
    },
    BaseFile {
        name: "cutscene1_521.bin",
        lba: 0x0521,
        sectors: 0x13A,
    },
    BaseFile {
        name: "cutscene2_921.bin",
        lba: 0x0921,
        sectors: 0x0FC,
    },
    // Intro scene (49 sectors per madou1pcetools sizing).
    BaseFile {
        name: "intro_21.bin",
        lba: 0x0021,
        sectors: 49,
    },
    // Loading screen.
    BaseFile {
        name: "loading_1129.bin",
        lba: 0x1129,
        sectors: 48,
    },
    // Main dungeon engine + scripts.
    BaseFile {
        name: "dungeon_12B1.bin",
        lba: 0x12B1,
        sectors: 101,
    },
    // Error/diagnostic screens.
    BaseFile {
        name: "error_accard_1221.bin",
        lba: 0x1221,
        sectors: 1,
    },
    BaseFile {
        name: "error_clearbak_1269.bin",
        lba: 0x1269,
        sectors: 1,
    },
    BaseFile {
        name: "error_clearfiles_12D9.bin",
        lba: 0x12D9,
        sectors: 1,
    },
];

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
