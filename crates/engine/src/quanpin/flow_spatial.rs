//! FlowSpatial V0.1：全拼触点的有限替代路径，复用原有词格和字面纠错。
//!
//! 固定二维高斯先验只作为实验起点，不是 Google 的生产模型，也不训练或保存触点。
//! 后续需要将逐键概率直接并入词格，并以实测数据拟合个性化参数。

use crate::pinyin::segment::{cut_pinyin_greedy, is_complete_pinyin_input, join_segments};
use crate::types::{FuzzyPinyinOptions, QueryRequest, SchemeType, WordItem};

use super::QuanpinDictionary;

const MAX_INPUT: usize = 48;
const MAX_QUERIES: usize = 2;
// 只考虑相对于命中键仍有相当似然的替代键，避免键心输入引出无关拼音。
const MIN_LOG_RATIO: f64 = -1.75;

fn folded_eq(code: &str, raw: &str) -> bool {
    code.bytes().filter(|&b| b != b'\'').eq(raw.bytes())
}

fn alternatives(request: &QueryRequest) -> Vec<(String, f64)> {
    let raw = &request.raw_input;
    if request.scheme != SchemeType::Quanpin
        || !request.valid
        || !request.enable_quanpin_autocorrect_neighbor
        || raw.len() < 2
        || raw.len() > MAX_INPUT
        || request.raw_input_with_cases != *raw
        || !raw.bytes().all(|b| b.is_ascii_lowercase())
        || request.key_touches.len() != raw.len()
    {
        return Vec::new();
    }
    let Some(geometry) = &request.key_geometry else {
        return Vec::new();
    };
    let mut edits = Vec::new();
    for (position, (pressed, touch)) in raw.bytes().zip(&request.key_touches).enumerate() {
        let Some(touch) = *touch else { continue };
        for candidate in b'a'..=b'z' {
            if let Some(score) = geometry.flow_spatial_log_ratio(pressed, touch, candidate) {
                if score >= MIN_LOG_RATIO {
                    edits.push((position, candidate, score));
                }
            }
        }
    }
    edits.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
    edits.into_iter().filter_map(|(position, candidate, score)| {
        let mut letters = raw.as_bytes().to_vec();
        letters[position] = candidate;
        let spelling = String::from_utf8(letters).ok()?;
        // 本次只查完整合法拼音，漏字、多字、简拼等保留原纠错链路。
        is_complete_pinyin_input(&spelling).then_some((spelling, score))
    }).take(MAX_QUERIES).collect()
}

pub(super) fn augment(
    dictionary: &mut QuanpinDictionary,
    request: &QueryRequest,
    rows: &mut Vec<WordItem>,
) {
    let alternatives = alternatives(request);
    if alternatives.is_empty() {
        return;
    }
    // 不主动替换原有首选或用户固定候选；重排器的既有质量门槛照常生效。
    let mut seat = usize::from(!rows.is_empty());
    while seat < rows.len() && rows[seat].fixed_position != 0 {
        seat += 1;
    }
    for (spelling, score) in alternatives {
        let segmentation = join_segments(&cut_pinyin_greedy(&spelling, true));
        if segmentation.is_empty() {
            continue;
        }
        // 每条空间路径用原有词典/词格解码，不递归触发纠错或模糊音。
        let candidates = dictionary.query(&spelling, &segmentation, 0, FuzzyPinyinOptions::default());
        let Some(mut candidate) = candidates.into_iter().find(|row| {
            (row.source.is_dictionary() || row.sentence_association)
                && row.corrected_from.is_empty()
                && !row.fuzzy
                && !row.canonical_pinyin.is_empty()
                && folded_eq(&row.pinyin, &spelling)
                && folded_eq(&row.canonical_pinyin, &spelling)
        }) else { continue };
        // 只让回答整串输入的候选进入补充路径，避免选中后剩下错误的组字。
        if let Some(index) = rows.iter().position(|row| row.word == candidate.word) {
            if index < seat || rows[index].fixed_position != 0
                || !folded_eq(&rows[index].canonical_pinyin, &spelling)
                || !folded_eq(&rows[index].pinyin, &request.raw_input)
                || rows[index].corrected_from.is_empty()
            {
                continue;
            }
            candidate = rows.remove(index);
        }
        candidate.pinyin = if folded_eq(&request.segmentation, &request.raw_input) {
            request.segmentation.as_str().into()
        } else {
            request.raw_input.as_str().into()
        };
        candidate.corrected_from = request.raw_input.as_str().into();
        candidate.fixed_position = 0;
        candidate.touch_supported = true;
        candidate.confident_correction = false;
        if candidate.sentence_association {
            // 空间似然只扣不加，避免额外路径的分数凭空升高。
            candidate.weight = candidate.weight.saturating_sub((-score.min(0.0) * 1000.0) as i64);
        }
        rows.insert(seat.min(rows.len()), candidate);
        seat += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quanpin::{fixture::Fixture, QuanpinEngine, QuanpinScheme};
    use crate::touch::{KeyGeometry, KeyTouch};
    use crate::types::SchemeKey;
    use std::sync::Arc;

    fn geometry(id: u32) -> Arc<KeyGeometry> {
        let mut keys = [[0.0; 4]; 26];
        for (row, (letters, offset)) in [("qwertyuiop", 0.0), ("asdfghjkl", 0.5), ("zxcvbnm", 1.0)].iter().enumerate() {
            for (column, letter) in letters.bytes().enumerate() {
                keys[usize::from(letter - b'a')] = [column as f32 + *offset, row as f32, 1.0, 1.0];
            }
        }
        Arc::new(KeyGeometry::new(id, &keys, None, &[]).unwrap())
    }

    fn touched(dx: i8) -> (QuanpinScheme, QueryRequest) {
        let mut scheme = QuanpinScheme::new();
        scheme.set_key_geometry(Some(geometry(1)));
        for (position, letter) in b"lan".iter().copied().enumerate() {
            scheme.set_pending_touch(Some(KeyTouch { dx: if position == 0 { dx } else { 0 }, dy: 0, copy: 0 }));
            scheme.handle_key(SchemeKey::Letter(letter));
        }
        let mut request = scheme.build_request();
        request.enable_quanpin_autocorrect_neighbor = true;
        (scheme, request)
    }

    #[test]
    fn flow_spatial_boundary_suggests_kan_but_center_does_not() {
        let (_, near) = touched(-9);
        assert!(alternatives(&near).iter().any(|(raw, _)| raw == "kan"));
        let (_, center) = touched(0);
        assert!(alternatives(&center).is_empty());
        let mut disabled = near.clone();
        disabled.enable_quanpin_autocorrect_neighbor = false;
        assert!(alternatives(&disabled).is_empty());
        disabled = near.clone();
        disabled.key_geometry = None;
        assert!(alternatives(&disabled).is_empty());
        disabled = near;
        disabled.key_touches.pop();
        assert!(alternatives(&disabled).is_empty());
    }

    #[test]
    fn flow_spatial_touch_lifecycle_clears_stale_coordinates() {
        let (mut scheme, request) = touched(-9);
        assert_eq!(request.key_touches.len(), 3);
        scheme.handle_key(SchemeKey::Backspace);
        assert_eq!(scheme.build_request().key_touches.len(), 2);
        scheme.set_key_geometry(Some(geometry(2)));
        assert!(scheme.build_request().key_touches.is_empty());
        scheme.set_pending_touch(Some(KeyTouch { dx: 0, dy: 0, copy: 0 }));
        scheme.handle_key(SchemeKey::Letter(b'n'));
        assert_eq!(scheme.build_request().key_touches.len(), 3);
        scheme.set_raw_input("kan", "kan");
        assert!(scheme.build_request().key_touches.is_empty());
        scheme.reset();
        assert!(scheme.build_request().key_touches.is_empty());
    }

    #[test]
    fn flow_spatial_engine_offers_full_correction_without_displacing_first() {
        let fixture = Fixture::new();
        fixture.insert("lan", "蓝", 10000).insert("kan", "看", 9000);
        let (_, near) = touched(-9);
        let mut plain = near.clone();
        plain.key_geometry = None;
        plain.key_touches.clear();
        let mut engine = QuanpinEngine::new(&fixture.paths);
        let baseline = engine.query(&plain, None);
        let (_, center) = touched(0);
        assert_eq!(baseline, engine.query(&center, None));
        let corrected = engine.query(&near, None);
        assert_eq!(baseline.first().map(|r| &r.word), corrected.first().map(|r| &r.word));
        let row = corrected.iter().take(3).find(|r| r.word == "看").expect("边缘触点提供正确候选");
        assert_eq!(row.canonical_pinyin, "kan");
        assert_eq!(row.corrected_from, "lan");
        assert!(row.touch_supported);
        assert_eq!(baseline, engine.query(&plain, None), "触点结果不得污染无触点缓存");
    }
}
