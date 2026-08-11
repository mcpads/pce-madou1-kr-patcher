use super::*;

#[test]
fn production_default_uses_only_complete_translations() {
    assert_eq!(
        resolve_include_stages(&[], false).unwrap(),
        vec![Stage::Complete]
    );
}

#[test]
fn map_message_poc_defaults_to_raw_translation() {
    assert_eq!(resolve_include_stages(&[], true).unwrap(), vec![Stage::Raw]);
}

#[test]
fn explicit_preview_stage_is_preserved() {
    let requested = vec!["needs_review".to_string()];
    assert_eq!(
        resolve_include_stages(&requested, false).unwrap(),
        vec![Stage::NeedsReview]
    );
}

#[test]
fn unknown_stage_is_rejected() {
    let requested = vec!["review-ish".to_string()];
    assert!(resolve_include_stages(&requested, false).is_err());
}
