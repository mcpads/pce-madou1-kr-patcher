use super::*;
use crate::build::subtitle_patch::CATALOG;
use crate::graphics::{encode_sprite_block, spriteblock_scanline_peak};

#[test]
fn production_corpus_typesets_all_82_frames_within_sprite_budget() {
    let typesetter =
        CaptionTypesetter::from_ttf(Path::new("assets/fonts/MaplestoryBold.ttf")).unwrap();
    let mut total = 0;
    for scene in CATALOG {
        let captions = load_scene_captions(
            Path::new("assets/translations/subtitles"),
            scene.name,
            scene.frame_count,
        )
        .unwrap();
        for caption in captions {
            let rendered = typesetter.render(&caption.text).unwrap_or_else(|error| {
                panic!(
                    "{}/{} {:?}: {error:#}",
                    scene.name, caption.frame, caption.text
                )
            });
            assert_eq!(rendered.image.width, CAPTION_WIDTH);
            assert_eq!(rendered.image.height, CAPTION_HEIGHT);
            assert!((1..=CAPTION_MAX_LINES).contains(&rendered.lines.len()));
            let block = encode_sprite_block(&rendered.image, 0, scene.frame_y_off(caption.frame));
            let peak = spriteblock_scanline_peak(&block).unwrap();
            assert!(
                peak <= 14,
                "{}/{} has scanline peak {peak}",
                scene.name,
                caption.frame
            );
            total += 1;
        }
    }
    assert_eq!(total, 82);
}

#[test]
fn parser_rejects_missing_or_out_of_order_frames() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("intro.tsv"),
        "frame\tspeaker\tkr\tstatus\tnote\n01\t선생님\t문장\tneeds_review\t\n",
    )
    .unwrap();
    let error = load_scene_captions(temp.path(), "intro", 1).unwrap_err();
    assert!(error.to_string().contains("expected frame 00"));
}

#[test]
fn parser_accepts_an_empty_optional_note() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("intro.tsv"),
        "frame\tspeaker\tkr\tstatus\tnote\n00\t선생님\t문장\tneeds_review\n",
    )
    .unwrap();
    let captions = load_scene_captions(temp.path(), "intro", 1).unwrap();
    assert_eq!(captions[0].text, "문장");
    assert_eq!(captions[0].status, CaptionStatus::NeedsReview);
}
