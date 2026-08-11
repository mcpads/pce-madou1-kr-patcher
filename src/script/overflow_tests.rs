//! Tests for the per-entry overflow simulator.

use std::collections::BTreeMap;

use super::*;
use crate::script::engine_spec::{BoxKind, TextEngineSpec};
use crate::script::parse::{Token, TokenKind};

fn op_token(byte: u8, _name: &'static str) -> Token {
    Token {
        kind: TokenKind::Op {
            byte,
            params: [0, 0],
            params_len: 0,
        },
        offset: 0,
    }
}

fn text_token(s: &str) -> Token {
    Token {
        kind: TokenKind::Text {
            decoded: s.to_string(),
            raw_bytes: s.as_bytes().to_vec(),
        },
        offset: 0,
    }
}

#[test]
fn clean_short_entry_no_violations() {
    // [centerbox][clear] "안녕" [end]
    let tokens = vec![
        op_token(0x02, "centerbox"),
        op_token(0x07, "clear"),
        text_token("안녕"),
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(v.is_empty(), "expected no violations, got {v:?}");
}

#[test]
fn line_too_wide_emits_violation() {
    // 50-char string blown into a leftbox (limit 9 chars).
    let big: String = "가".repeat(50);
    let tokens = vec![
        op_token(0x00, "leftbox"),
        text_token(&big),
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.iter().any(|x| matches!(
            x,
            Violation::LineTooWide {
                line: 0,
                char_count: 50,
                limit: 9,
                ..
            }
        )),
        "expected LineTooWide(50>9), got {v:?}"
    );
}

#[test]
fn too_many_br_emits_too_many_lines() {
    // five `br`s in a left box (max_lines = 3) should fire TooManyLines.
    let mut tokens = vec![op_token(0x00, "leftbox")];
    for _ in 0..5 {
        tokens.push(op_token(0x03, "br"));
    }
    tokens.push(op_token(0x0A, "end"));
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.iter()
            .any(|x| matches!(x, Violation::TooManyLines { limit: 3, .. })),
        "expected TooManyLines, got {v:?}"
    );
    assert!(
        v.iter().all(|finding| !is_hard_violation(finding)),
        "original JP uses scrolling beyond three visible rows, so this must stay advisory: {v:?}"
    );
}

#[test]
fn op_clear_resets_cursor() {
    // 7 chars on line 0, br, br (line=2), clear (back to 0,0), 7 chars.
    // limit=9 / max_lines=3 — should be clean.
    let tokens = vec![
        op_token(0x00, "leftbox"),
        text_token("가나다라마바사"), // 7 chars
        op_token(0x03, "br"),
        op_token(0x03, "br"),
        op_token(0x07, "clear"),
        text_token("가나다라마바사"), // 7 chars on line 0
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(v.is_empty(), "expected clean after clear, got {v:?}");
}

#[test]
fn op_clear_goto_line2_resets_to_line_one() {
    // After clear_goto_line2, line=1, x=0. Two more `br`s would push to
    // line=3 and trip TooManyLines (max=3 → line index 3 >= limit).
    let tokens = vec![
        op_token(0x00, "leftbox"),
        op_token(0x08, "clear_goto_line2"),
        op_token(0x03, "br"),
        op_token(0x03, "br"),
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.iter()
            .any(|x| matches!(x, Violation::TooManyLines { .. })),
        "expected TooManyLines after clear_goto_line2 + 2 br, got {v:?}"
    );
}

#[test]
fn op_centerbox_uses_wider_limit() {
    // 15 chars on line 0 — fits in centerbox (19) but blows leftbox (9).
    let line: String = "가".repeat(15);
    let tokens = vec![
        op_token(0x02, "centerbox"),
        text_token(&line),
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.is_empty(),
        "expected clean centerbox 15-char line, got {v:?}"
    );

    // Same 15-char line in a leftbox should violate.
    let tokens2 = vec![
        op_token(0x00, "leftbox"),
        text_token(&line),
        op_token(0x0A, "end"),
    ];
    let v2 = check_entry(&tokens2, &spec, BoxKind::Left);
    assert!(
        v2.iter()
            .any(|x| matches!(x, Violation::LineTooWide { .. })),
        "expected LineTooWide on leftbox 15-char line, got {v2:?}"
    );
}

#[test]
fn unknown_op_byte_warns() {
    // Synthesise a 0x55 unknown byte token.
    let tokens = vec![Token {
        kind: TokenKind::UnknownByte { byte: 0x55 },
        offset: 0x42,
    }];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.iter().any(|x| matches!(
            x,
            Violation::UnknownOpAt {
                offset: 0x42,
                byte: 0x55
            }
        )),
        "expected UnknownOpAt, got {v:?}"
    );
}

#[test]
fn needs_emulator_check_for_loose_invariants() {
    // verbose=true (advisory_active) — should always tag the entry with
    // at least one NeedsEmulatorCheck about the hardcoded max_lines.
    let spec = TextEngineSpec {
        emit_emulator_check_advisories: true,
        ..TextEngineSpec::default()
    };
    let tokens = vec![text_token("test"), op_token(0x0A, "end")];
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.iter().any(|x| matches!(
            x,
            Violation::NeedsEmulatorCheck { reason } if reason.contains("max_lines")
        )),
        "expected NeedsEmulatorCheck advisory on max_lines, got {v:?}"
    );
}

#[test]
fn inline_insert_op_emits_advisory_when_verbose() {
    let spec = TextEngineSpec {
        emit_emulator_check_advisories: true,
        ..TextEngineSpec::default()
    };
    let tokens = vec![
        op_token(0x00, "leftbox"),
        op_token(0x0B, "enemy"),
        op_token(0x0A, "end"),
    ];
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.iter().any(|x| matches!(
            x,
            Violation::NeedsEmulatorCheck { reason } if reason.contains("enemy")
        )),
        "expected enemy-insert advisory under verbose, got {v:?}"
    );
}

#[test]
fn inline_insert_op_silent_when_not_verbose() {
    let spec = TextEngineSpec::default();
    let tokens = vec![
        op_token(0x00, "leftbox"),
        op_token(0x0B, "enemy"),
        op_token(0x0A, "end"),
    ];
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.is_empty(),
        "advisories should stay silent when not verbose, got {v:?}"
    );
}

#[test]
fn known_inline_width_contributes_to_the_active_line() {
    let tokens = vec![
        op_token(0x00, "leftbox"),
        op_token(0x0B, "enemy"),
        text_token(" 등장!"),
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let widths = BTreeMap::from([("enemy".to_string(), 8)]);
    let v = check_entry_with_inline_widths(&tokens, &spec, BoxKind::Left, &widths);
    assert!(
        v.iter().any(|x| matches!(
            x,
            Violation::LineTooWide {
                line: 0,
                char_count: 12,
                limit: 9,
                ..
            }
        )),
        "expected the 8-cell enemy name plus suffix to overflow, got {v:?}"
    );
}

#[test]
fn known_inline_width_is_safe_when_split_onto_its_own_line() {
    let tokens = vec![
        op_token(0x00, "leftbox"),
        op_token(0x0B, "enemy"),
        op_token(0x03, "br"),
        text_token("등장!"),
        op_token(0x03, "br"),
        op_token(0x12, "enemy_toughness_message"),
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let widths = BTreeMap::from([
        ("enemy".to_string(), 8),
        ("enemy_toughness_message".to_string(), 9),
    ]);
    let v = check_entry_with_inline_widths(&tokens, &spec, BoxKind::Left, &widths);
    assert!(
        v.is_empty(),
        "expected the three-line encounter to fit, got {v:?}"
    );
}

#[test]
fn end_short_circuits_iteration() {
    // tokens after `end` should not be simulated. Stuff a 50-char run
    // *after* `end`; clean.
    let big: String = "가".repeat(50);
    let tokens = vec![
        op_token(0x00, "leftbox"),
        op_token(0x0A, "end"),
        text_token(&big),
    ];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(v.is_empty(), "expected end to short-circuit, got {v:?}");
}

#[test]
fn box_switch_resets_cursor_to_top_left() {
    // 8 chars on left, then switch to centerbox, br, br, br — the three
    // brs push line index from 0 (after switch reset) up to 3 in
    // centerbox, which has max_lines=3 too → violation.
    let tokens = vec![
        op_token(0x00, "leftbox"),
        text_token("가나다라마바사아"), // 8 chars
        op_token(0x02, "centerbox"),
        op_token(0x03, "br"),
        op_token(0x03, "br"),
        op_token(0x03, "br"),
        op_token(0x0A, "end"),
    ];
    let spec = TextEngineSpec::default();
    let v = check_entry(&tokens, &spec, BoxKind::Left);
    assert!(
        v.iter().any(|x| matches!(
            x,
            Violation::TooManyLines {
                box_kind: BoxKind::Center,
                ..
            }
        )),
        "expected TooManyLines on centerbox after switch, got {v:?}"
    );
}
