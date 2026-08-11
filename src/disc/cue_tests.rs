use super::*;

const REDUMP_CUE: &str = r#"CATALOG 0000000000000
FILE "Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 01).bin" BINARY
  TRACK 01 AUDIO
    INDEX 01 00:00:00
FILE "Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 02).bin" BINARY
  TRACK 02 MODE1/2352
    INDEX 00 00:00:00
    INDEX 01 00:03:00
FILE "Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 03).bin" BINARY
  TRACK 03 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
"#;

#[test]
fn parses_redump_cue() {
    let cue = CueSheet::parse(REDUMP_CUE, std::path::Path::new(".")).unwrap();
    assert_eq!(cue.catalog.as_deref(), Some("0000000000000"));
    assert_eq!(cue.tracks.len(), 3);

    assert_eq!(cue.tracks[0].number, 1);
    assert_eq!(cue.tracks[0].mode, TrackMode::Audio);

    assert_eq!(cue.tracks[1].number, 2);
    assert_eq!(cue.tracks[1].mode, TrackMode::Mode1_2352);
    assert_eq!(cue.tracks[1].indices.len(), 2);
    assert_eq!(cue.tracks[1].indices[0].number, 0);
    assert_eq!(cue.tracks[1].indices[0].sector, 0);
    assert_eq!(cue.tracks[1].indices[1].number, 1);
    assert_eq!(cue.tracks[1].indices[1].sector, 3 * 75); // 00:03:00 = 225 sectors
}

#[test]
fn data_track_returns_first_mode1() {
    let cue = CueSheet::parse(REDUMP_CUE, std::path::Path::new(".")).unwrap();
    let data = cue.data_track().unwrap();
    assert_eq!(data.number, 2);
}

#[test]
fn parse_msf_basic() {
    assert_eq!(parse_msf("00:00:00").unwrap(), 0);
    assert_eq!(parse_msf("00:01:00").unwrap(), 75);
    assert_eq!(parse_msf("00:02:00").unwrap(), 150);
    assert_eq!(parse_msf("01:00:00").unwrap(), 60 * 75);
    assert_eq!(parse_msf("00:00:74").unwrap(), 74);
}

#[test]
fn parse_msf_rejects_bad_input() {
    assert!(parse_msf("garbage").is_err());
    assert!(parse_msf("00:00").is_err());
}

#[test]
fn track_mode_sizes() {
    assert_eq!(TrackMode::Audio.sector_size(), 2352);
    assert_eq!(TrackMode::Audio.user_data_size(), 2352);
    assert_eq!(TrackMode::Mode1_2352.sector_size(), 2352);
    assert_eq!(TrackMode::Mode1_2352.user_data_size(), 2048);
}

#[test]
fn rejects_unsupported_mode() {
    let bad = r#"FILE "x.bin" BINARY
  TRACK 01 MODE2/2336
    INDEX 01 00:00:00
"#;
    assert!(CueSheet::parse(bad, std::path::Path::new(".")).is_err());
}
