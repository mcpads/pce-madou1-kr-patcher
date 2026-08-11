use super::*;

#[test]
fn title_subtitle_replaces_generated_ink_with_palette_exact_text() {
    let untouched = [255, 145, 0, 255];
    let mut image = RgbaImage {
        width: 320,
        height: 160,
        data: untouched.repeat(320 * 160),
    };

    let rendered = overlay_title_subtitle(&mut image).unwrap();
    assert_eq!(rendered.font_size_px, 10);
    assert!(rendered.fill_pixels > 0);
    assert!(rendered.outline_pixels > 0);
    assert!(rendered.shadow_pixels > 0);
    assert_eq!(
        image.pixel(PLAQUE_TEXT_RECT.x - 1, PLAQUE_TEXT_RECT.y),
        tuple(untouched)
    );

    let mut fill = 0;
    let mut outline = 0;
    let mut shadow = 0;
    let mut background = 0;
    for y in PLAQUE_TEXT_RECT.y..PLAQUE_TEXT_RECT.y + PLAQUE_TEXT_RECT.height {
        for x in PLAQUE_TEXT_RECT.x..PLAQUE_TEXT_RECT.x + PLAQUE_TEXT_RECT.width {
            match image.pixel(x, y) {
                pixel if pixel == tuple(TEXT_FILL) => fill += 1,
                pixel if pixel == tuple(TEXT_OUTLINE) => outline += 1,
                pixel if pixel == tuple(TEXT_SHADOW) => shadow += 1,
                pixel if pixel == tuple(PLAQUE_BACKGROUND) => background += 1,
                other => panic!("unexpected title subtitle pixel {other:?} at ({x},{y})"),
            }
        }
    }
    assert_eq!(fill, rendered.fill_pixels);
    assert_eq!(outline, rendered.outline_pixels);
    assert_eq!(shadow, rendered.shadow_pixels);
    assert!(background > 0);
}
