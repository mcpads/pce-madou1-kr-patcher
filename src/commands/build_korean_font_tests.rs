use super::*;
use tempfile::TempDir;

fn locate_test_ttf() -> Option<std::path::PathBuf> {
    let candidates = [
        "assets/fonts/MaplestoryBold.ttf",
        "assets/fonts/Galmuri11.ttf",
        "assets/fonts/Galmuri9.ttf",
    ];
    for c in &candidates {
        let p = std::path::PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

#[test]
fn writes_glyph_sheet_and_manifest_from_slot_table() {
    let Some(ttf) = locate_test_ttf() else {
        eprintln!("skip: no TTF in assets/fonts/");
        return;
    };
    let tmp = TempDir::new().unwrap();
    let slot_table = tmp.path().join("slots.tsv");
    let output = tmp.path().join("sheet.bin");
    let manifest = tmp.path().join("sheet.json");
    std::fs::write(
        &slot_table,
        "# glyph_id\tbytes_hex\tcodepoint\tsymbol\n0\tF040\tU+D55C\t한\n1\tF041\tU+AE00\t글\n",
    )
    .unwrap();

    run(Args {
        slot_table,
        font: ttf,
        output: output.clone(),
        manifest: manifest.clone(),
        size: 16.0,
        threshold: 128,
        y_offset: 0,
        allow_empty_glyphs: false,
    })
    .unwrap();

    assert_eq!(std::fs::read(&output).unwrap().len(), 2 * GLYPH16_BYTES);
    let manifest_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(manifest_json["assigned_slots"], 2);
    assert_eq!(manifest_json["sheet_bytes"], 2 * GLYPH16_BYTES);
    assert_eq!(manifest_json["empty_glyphs"].as_array().unwrap().len(), 0);
}
