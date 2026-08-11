use super::*;

#[test]
fn compiles_ascii_lines_colours_and_end_marker() {
    let bytes = compile_credits("# comment\n@color 03\n STAFF\n\n@end\n").unwrap();
    assert_eq!(
        bytes,
        vec![
            0x1B, 0x03, b' ', b'S', b'T', b'A', b'F', b'F', 0x0D, 0x0D, 0x1A
        ]
    );
}

#[test]
fn rejects_non_ascii_and_missing_end() {
    assert!(
        compile_credits("한글\n@end\n")
            .unwrap_err()
            .to_string()
            .contains("ASCII")
    );
    assert!(
        compile_credits("STAFF\n")
            .unwrap_err()
            .to_string()
            .contains("missing @end")
    );
}

#[test]
fn rejects_content_after_end() {
    assert!(
        compile_credits("@end\nMORE\n")
            .unwrap_err()
            .to_string()
            .contains("after @end")
    );
}

#[test]
fn source_hash_contract_rejects_unknown_intro() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("credits.txt");
    std::fs::write(&source, "@end\n").unwrap();
    let intro = vec![0u8; CREDITS_FILE_OFFSET as usize + CREDITS_CAPACITY];
    let err = plan_credits_patch(&intro, &source).unwrap_err();
    assert!(
        err.to_string()
            .contains("unsupported original credits span")
    );
}

#[test]
fn project_credits_fit_the_original_slot() {
    let source = include_str!("../../assets/translations/credits.txt");
    let compiled = compile_credits(source).unwrap();
    assert!(compiled.len() <= CREDITS_CAPACITY);
    assert_eq!(compiled.last(), Some(&0x1A));
}
