//! FlowSpatial：参考 Sivek & Riley (2022) 第 2、3、4 节及附录 A 的端侧高斯个性化。
//! https://arxiv.org/abs/2209.11311
//! 中文全拼的阈值、字词图边预算、样本准入属于本项目设计，尚未在真实用户上拟合。

use std::collections::VecDeque;
use std::path::PathBuf;

mod profiles;

use crate::pinyin::segment::{cut_pinyin_greedy, is_complete_pinyin_input, join_segments, split_segments};
use crate::touch::{KeyGeometry, KeyRect};
use crate::types::{QueryRequest, SchemeType, WordItem};

const BUCKET_SIZE: u32 = 200;
const BUCKETS: usize = 4;
const CLUSTERS: usize = 7;
// 论文各语言实验的基线尺度；中文仍需独立校准。
const SIGMA: f64 = 0.55;
// 以下是 FlowIME 的保守实验门槛，并非 Google 生产参数。
const MIN_TRAINING: u32 = 200;
const MIN_CHILD: u32 = 10;
const REFIT_EVERY: u32 = 20;
const MAX_INPUT: usize = 48;
const MAX_SPAN: usize = 3;
const PATH_BEAM: usize = 12;
const MAX_EDITS: usize = 2;
const MAX_KEY_COST_DELTA: f64 = 0.9;
const MAX_DISTANCE: f64 = 1.15;
const MAX_PLANNED: usize = 96;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Stats {
    n: u32,
    sx: f64,
    sy: f64,
}

impl Stats {
    fn add(&mut self, other: Self) {
        self.n += other.n;
        self.sx += other.sx;
        self.sy += other.sy;
    }
    fn objective(self) -> f64 {
        if self.n == 0 { 0.0 } else {
            (self.sx * self.sx + self.sy * self.sy) / f64::from(self.n)
        }
    }
}

#[derive(Debug, PartialEq)]
struct Bucket {
    count: u32,
    keys: [Stats; 26],
}
impl Default for Bucket {
    fn default() -> Self {
        Self { count: 0, keys: [Stats::default(); 26] }
    }
}

/// 当前布局的本地模型。持久化内容只有按键聚合统计，没有文字或触点序列。
#[derive(Default)]
pub(super) struct PersonalSpatial {
    rects: Option<[KeyRect; 26]>,
    buckets: VecDeque<Bucket>,
    offsets: [(f64, f64); 26],
    since_fit: u32,
    journal: Option<PathBuf>,
    learning_paused: bool,
}

impl PersonalSpatial {
    pub(super) fn new(journal: Option<PathBuf>) -> Self {
        Self { journal, ..Self::default() }
    }

    pub(super) fn disable_storage(&mut self) {
        *self = Self { learning_paused: true, ..Self::default() };
    }

    fn bind(&mut self, rects: &[KeyRect; 26]) {
        if self.rects.as_ref() != Some(rects) {
            self.rects = Some(*rects);
            let buckets = self.journal.as_deref()
                .and_then(|path| profiles::load(path, rects).ok()).unwrap_or_default();
            self.restore(buckets);
        }
    }

    fn restore(&mut self, buckets: VecDeque<Bucket>) {
        self.buckets = buckets;
        self.since_fit = 0;
        self.refit();
    }

    fn apply(&mut self, observations: &[(usize, f64, f64)]) {
        for &(key, dx, dy) in observations {
            self.add(key, dx, dy);
        }
        if self.since_fit >= REFIT_EVERY && self.total() >= MIN_TRAINING {
            self.refit();
        }
    }

    fn total(&self) -> u32 {
        self.buckets.iter().map(|b| b.count).sum()
    }

    fn add(&mut self, key: usize, dx: f64, dy: f64) {
        if !dx.is_finite() || !dy.is_finite() || dx.abs() > 1.0 || dy.abs() > 1.0 {
            return;
        }
        if self.buckets.back().is_none_or(|b| b.count == BUCKET_SIZE) {
            if self.buckets.len() == BUCKETS {
                self.buckets.pop_front();
            }
            self.buckets.push_back(Bucket::default());
        }
        let bucket = self.buckets.back_mut().expect("bucket just ensured");
        bucket.count += 1;
        bucket.keys[key].add(Stats { n: 1, sx: dx, sy: dy });
        self.since_fit += 1;
    }

    fn refit(&mut self) {
        let Some(rects) = &self.rects else { return };
        if self.total() < MIN_TRAINING {
            self.offsets = [(0.0, 0.0); 26];
            return;
        }
        let mut stats = [Stats::default(); 26];
        for bucket in &self.buckets {
            for (total, stat) in stats.iter_mut().zip(bucket.keys) {
                total.add(stat);
            }
        }
        self.offsets = fit_clusters(rects, &stats);
        self.since_fit = 0;
    }

    /// 明确选词是监督信号：字面和纠错候选都可提供标签，但简拼、补全、
    /// 模糊音、部分上屏以及对齐有歧义的样本不参与学习。
    pub(super) fn learn(&mut self, request: &QueryRequest, chosen: &WordItem,
        retry: Option<&crate::touch::feedback::RetryTouch>, now: crate::time::Instant)
    {
        if self.learning_paused { return; }
        let Some(geometry) = request.key_geometry.as_deref() else { return };
        let Some(rects) = geometry.flow_rects() else { return };
        let raw = request.raw_input.as_str();
        let canonical = chosen.canonical_pinyin.as_str();
        if request.scheme != SchemeType::Quanpin || !request.valid
            || raw.is_empty() || raw.len() > MAX_INPUT
            || request.raw_input_with_cases != raw
            || !raw.bytes().all(|b| b.is_ascii_lowercase())
            || request.key_touches.len() != raw.len()
            || request.key_touches.iter().any(Option::is_none)
            || chosen.scheme != SchemeType::Quanpin || chosen.fuzzy
            || !(chosen.source.is_dictionary() || chosen.sentence_association && !chosen.source.is_online())
            || canonical.is_empty()
            || canonical.split('\'').count() != chosen.word.chars().count()
            || !canonical.split('\'').all(crate::pinyin::syllables::is_intact)
            || crate::text::count_han_chars(&chosen.word) != chosen.word.chars().count()
        { return; }

        let target: Vec<u8> = canonical.bytes().filter(|&b| b != b'\'').collect();
        let literal = raw.as_bytes() == target.as_slice();
        if literal {
            if !chosen.corrected_from.is_empty() || !folded_eq(&chosen.pinyin, raw) {
                return;
            }
        } else if chosen.corrected_from.is_empty()
            || !folded_eq(&chosen.corrected_from, raw)
        {
            // 词典补全、简拼、联想等不是可靠的打错证据。
            return;
        }
        let Some(alignment) = crate::touch::feedback::align(raw.as_bytes(), &target) else { return };
        // 先校验所有错键的物理合理性。远键更可能是改口或错误候选，
        // 不能借它训练同一条样本的其它字母。
        let mut observations = Vec::with_capacity(raw.len() + 1);
        for ((pressed, touch), intended) in raw.bytes().zip(&request.key_touches).zip(alignment.intended) {
            let Some(intended) = intended else { continue };
            let Some(touch) = *touch else { return };
            let Some(observation) = Self::observation(geometry, rects, pressed, intended, touch) else { return };
            observations.push(observation);
        }
        if let Some((pressed, intended, touch)) = retry.and_then(|r| r.label(request, &target, now)) {
            if let Some(observation) = Self::observation(geometry, rects, pressed, intended, touch) {
                observations.push(observation);
            }
        }
        if observations.is_empty() { return; }
        self.bind(rects);
        if let Some(path) = self.journal.clone() {
            if profiles::record(&path, rects, self, &observations).is_ok() {
                return;
            }
        }
        // 写盘暂不可用也继续输入；保留本会话的统计。
        self.apply(&observations);
    }

    fn observation(geometry: &crate::touch::KeyGeometry, rects: &[KeyRect; 26],
        pressed: u8, intended: u8, touch: crate::touch::KeyTouch) -> Option<(usize, f64, f64)>
    {
        if !intended.is_ascii_lowercase() || !pressed.is_ascii_lowercase() { return None; }
        let point = geometry.flow_point(pressed, touch)?;
        let key = usize::from(intended - b'a');
        let [cx, cy, w, h] = rects[key];
        let dx = f64::from((point.0 - cx) / w);
        let dy = f64::from((point.1 - cy) / h);
        // 对齐与标签不等于触点一定正确：排除离目标键心过远的触点。
        // 采用独立于当前模型的几何门槛，避免模型只学习自己已相信的答案。
        if dx.is_finite() && dy.is_finite() && dx.abs() <= 1.0 && dy.abs() <= 1.0
            && dx * dx + dy * dy <= 1.0
        {
            Some((key, dx, dy))
        } else {
            None
        }
    }

    fn offset(&self, rects: &[KeyRect; 26], key: usize) -> (f64, f64) {
        if self.rects.as_ref() == Some(rects) { self.offsets[key] } else { (0.0, 0.0) }
    }

    fn cost(&self, rects: &[KeyRect; 26], point: (f32, f32), key: u8) -> (f64, f64) {
        let i = usize::from(key - b'a');
        let [cx, cy, w, h] = rects[i];
        let (ox, oy) = self.offset(rects, i);
        let dx = f64::from((point.0 - cx) / w) - ox;
        let dy = f64::from((point.1 - cy) / h) - oy;
        let distance = dx * dx + dy * dy;
        (distance / (2.0 * SIGMA * SIGMA), distance)
    }
}

fn pooled(keys: &[usize], stats: &[Stats; 26]) -> Stats {
    let mut sum = Stats::default();
    for &i in keys { sum.add(stats[i]); }
    sum
}

/// 附录 A：在所有叶节点枚举水平/垂直分割，贪心选择平方误差下降最大的分割。
/// 最小子簇样本数、向零收缩及偏移上限是 FlowIME 的冷启动安全约束。
fn fit_clusters(rects: &[KeyRect; 26], stats: &[Stats; 26]) -> [(f64, f64); 26] {
    let mut leaves = vec![(0..26).collect::<Vec<_>>()];
    while leaves.len() < CLUSTERS {
        let mut best = None;
        let mut best_gain = 1e-12;
        for (leaf, keys) in leaves.iter().enumerate() {
            let parent = pooled(keys, stats).objective();
            for axis in 0..2 {
                for &pivot in keys {
                    let split = rects[pivot][axis];
                    let (left, right): (Vec<usize>, Vec<usize>) =
                        keys.iter().copied().partition(|&i| rects[i][axis] < split);
                    let a = pooled(&left, stats);
                    let b = pooled(&right, stats);
                    if a.n < MIN_CHILD || b.n < MIN_CHILD { continue; }
                    let gain = a.objective() + b.objective() - parent;
                    if gain > best_gain {
                        best_gain = gain;
                        best = Some((leaf, left, right));
                    }
                }
            }
        }
        let Some((leaf, left, right)) = best else { break };
        leaves[leaf] = left;
        leaves.push(right);
    }
    let mut offsets = [(0.0, 0.0); 26];
    for keys in leaves {
        let s = pooled(&keys, stats);
        let n = f64::from(s.n) + 20.0;
        for i in keys {
            offsets[i] = ((s.sx / n).clamp(-0.45, 0.45), (s.sy / n).clamp(-0.45, 0.45));
        }
    }
    offsets
}

pub(super) fn folded_eq(code: &str, raw: &str) -> bool {
    code.bytes().filter(|&b| b != b'\'').eq(raw.bytes())
}

#[derive(Clone, Debug)]
pub(super) struct SpatialSpan {
    pub start: usize,
    pub end: usize,
    pub key: String,
    pub penalty: f64,
}

#[derive(Clone)]
struct Path {
    letters: Vec<u8>,
    cost: f64,
    edits: usize,
}

/// 每个跨度在字符级束搜索中保留多个可能字母，不再整句查询两次。
/// 全拼词格中的纠错边与字面边共同接受 n-gram/个人语言模型评分。
/// 可在最多三个原音节内重新切分；插入、删除、错序仍由原算法处理。
pub(super) fn plan(model: &mut PersonalSpatial, request: &QueryRequest) -> Vec<SpatialSpan> {
    let raw = request.raw_input.as_str();
    let Some(geometry) = request.key_geometry.as_deref() else { return Vec::new() };
    let Some(rects) = geometry.flow_rects() else { return Vec::new() };
    if request.scheme != SchemeType::Quanpin || !request.valid
        || !request.enable_quanpin_autocorrect_neighbor
        || raw.len() < 2 || raw.len() > MAX_INPUT
        || request.raw_input_with_cases != raw
        || !raw.bytes().all(|b| b.is_ascii_lowercase())
        || request.key_touches.len() != raw.len()
        || !folded_eq(&request.segmentation, raw)
    {
        return Vec::new();
    }
    let segments = split_segments(&request.segmentation);
    if segments.is_empty() || segments.iter().any(|s| s.is_empty()) { return Vec::new(); }
    if model.journal.is_some() { model.bind(rects); }
    let mut bounds = vec![0];
    for s in &segments { bounds.push(bounds.last().copied().unwrap_or(0) + s.len()); }
    let mut choices = Vec::with_capacity(raw.len());
    for (pressed, touch) in raw.bytes().zip(&request.key_touches) {
        let mut options = vec![(pressed, 0.0)];
        if let Some(point) = touch.and_then(|t| geometry.flow_point(pressed, t)) {
            let literal = model.cost(rects, point, pressed).0;
            for key in b'a'..=b'z' {
                if key == pressed { continue; }
                let (cost, distance) = model.cost(rects, point, key);
                let delta = cost - literal;
                if distance <= MAX_DISTANCE * MAX_DISTANCE && delta <= MAX_KEY_COST_DELTA {
                    options.push((key, delta));
                }
            }
        }
        options.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        choices.push(options);
    }
    if choices.iter().all(|options| options.len() == 1) { return Vec::new(); }
    let mut spans = Vec::new();
    for start in 0..segments.len() {
        for end in start + 1..=(start + MAX_SPAN).min(segments.len()) {
            let a = bounds[start];
            let b = bounds[end];
            if choices[a..b].iter().all(|c| c.len() == 1) { continue; }
            let mut paths = vec![Path { letters: Vec::new(), cost: 0.0, edits: 0 }];
            for pos in a..b {
                let mut next = Vec::new();
                for path in &paths {
                    for &(key, cost) in &choices[pos] {
                        let edits = path.edits + usize::from(key != raw.as_bytes()[pos]);
                        if edits > MAX_EDITS { continue; }
                        let mut letters = path.letters.clone();
                        letters.push(key);
                        next.push(Path { letters, cost: path.cost + cost, edits });
                    }
                }
                next.sort_by(|a, b| a.cost.total_cmp(&b.cost).then(a.edits.cmp(&b.edits)).then(a.letters.cmp(&b.letters)));
                next.truncate(PATH_BEAM);
                paths = next;
            }
            for path in paths {
                if path.edits == 0 { continue; }
                let Ok(spelling) = String::from_utf8(path.letters) else { continue };
                if !is_complete_pinyin_input(&spelling) { continue; }
                let cut = cut_pinyin_greedy(&spelling, true);
                if cut.is_empty() { continue; }
                // 空间代价是相对于字面路径的自然对数差，可以为负。
                // 固定的小编辑成本是本项目的安全先验，待中文数据标定。
                spans.push(SpatialSpan { start, end, key: join_segments(&cut), penalty: path.cost + 0.5 * path.edits as f64 });
            }
        }
    }
    spans.sort_by(|a, b| a.penalty.total_cmp(&b.penalty).then(a.start.cmp(&b.start)).then(a.end.cmp(&b.end)).then(a.key.cmp(&b.key)));
    spans.truncate(MAX_PLANNED);
    spans
}

pub(super) fn insert_candidate(rows: &mut Vec<WordItem>, request: &QueryRequest, mut candidate: WordItem) {
    let seat = usize::from(!rows.is_empty());
    let mut seat = seat;
    while seat < rows.len() && rows[seat].fixed_position != 0 { seat += 1; }
    if let Some(index) = rows.iter().position(|row| row.word == candidate.word) {
        if index < seat || rows[index].fixed_position != 0
            || rows[index].corrected_from.is_empty() { return; }
        rows.remove(index);
    }
    candidate.pinyin = request.segmentation.as_str().into();
    candidate.corrected_from = request.raw_input.as_str().into();
    candidate.touch_supported = true;
    candidate.confident_correction = false;
    rows.insert(seat.min(rows.len()), candidate);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quanpin::{fixture::Fixture, QuanpinEngine, QuanpinScheme};
    use crate::touch::KeyTouch;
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

    fn touched(text: &str, dx: i8) -> (QuanpinScheme, QueryRequest) {
        let mut scheme = QuanpinScheme::new();
        scheme.set_key_geometry(Some(geometry(1)));
        for letter in text.bytes() {
            scheme.set_pending_touch(Some(KeyTouch { dx: if letter == b'l' { dx } else { 0 }, dy: 0, copy: 0 }));
            scheme.handle_key(SchemeKey::Letter(letter));
        }
        let mut request = scheme.build_request();
        request.enable_quanpin_autocorrect_neighbor = true;
        (scheme, request)
    }

    #[test]
    fn flow_spatial_paper_buckets_expire_and_clusters_learn_opposite_offsets() {
        let g = geometry(1);
        let rects = g.flow_rects().unwrap();
        let mut model = PersonalSpatial::default();
        model.bind(rects);
        for _ in 0..400 {
            model.add(usize::from(b'a' - b'a'), 0.25, 0.1);
            model.add(usize::from(b'l' - b'a'), -0.25, -0.1);
        }
        model.refit();
        assert_eq!(model.total(), 800);
        assert!(model.offset(rects, 0).0 > 0.2);
        assert!(model.offset(rects, usize::from(b'l' - b'a')).0 < -0.2);
        model.add(0, 0.0, 0.0);
        assert_eq!(model.total(), 601);
        assert_eq!(model.buckets.len(), 4);
        let mut changed = *rects;
        changed[0][2] *= 1.1;
        model.bind(&changed);
        assert_eq!(model.total(), 0);
        assert_eq!(model.offset(&changed, 0), (0.0, 0.0));
    }

    #[test]
    fn flow_spatial_retains_learning_across_sessions_and_isolates_key_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("user.db");
        drop(crate::user_dictionary::journal::open_journal(&journal).unwrap());
        let (_, request) = touched("lan", -5);
        let chosen = WordItem::new("lan", "蓝", 100, crate::types::CandidateSource::Database, "lan");
        let rects = request.key_geometry.as_ref().unwrap().flow_rects().unwrap();
        let mut first = PersonalSpatial::new(Some(journal.clone()));
        for _ in 0..40 {
            first.learn(&request, &chosen, None, crate::time::Instant::now());
        }
        assert_eq!(first.total(), 120);
        drop(first);

        let mut second = PersonalSpatial::new(Some(journal.clone()));
        plan(&mut second, &request);
        assert_eq!(second.total(), 120, "the first query restores the layout");
        for _ in 0..30 {
            second.learn(&request, &chosen, None, crate::time::Instant::now());
        }
        assert_eq!(second.total(), 210);
        let key_index = usize::from(b'l' - b'a');
        let offset = second.offset(rects, key_index);
        assert!(offset.0 < -0.05);

        let mut wider = *rects;
        wider[0][2] *= 1.1;
        second.bind(&wider);
        assert_eq!(second.total(), 0, "one wider key has a distinct layout");
        profiles::record(&journal, &wider, &mut second, &[(0, 0.2, 0.0)]).unwrap();
        assert_eq!(second.total(), 1);
        plan(&mut second, &request);
        assert_eq!(second.total(), 210, "switching back restores the original layout");
        assert!((second.offset(rects, key_index).0 - offset.0).abs() < 0.01);

        second.disable_storage();
        plan(&mut second, &request);
        second.learn(&request, &chosen, None, crate::time::Instant::now());
        assert_eq!(second.total(), 0, "a private session neither loads nor learns");
    }

    #[test]
    fn flow_spatial_writes_merge_with_another_session_using_the_same_layout() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("user.db");
        drop(crate::user_dictionary::journal::open_journal(&journal).unwrap());
        let (_, request) = touched("lan", -5);
        let chosen = WordItem::new("lan", "蓝", 100, crate::types::CandidateSource::Database, "lan");
        let mut first = PersonalSpatial::new(Some(journal.clone()));
        let mut second = PersonalSpatial::new(Some(journal));
        plan(&mut first, &request);
        plan(&mut second, &request);
        first.learn(&request, &chosen, None, crate::time::Instant::now());
        second.learn(&request, &chosen, None, crate::time::Instant::now());
        assert_eq!(second.total(), 6, "the second session must not overwrite the first");
    }

    #[test]
    fn flow_spatial_boundary_and_two_edits_form_word_spans() {
        let mut model = PersonalSpatial::default();
        let (_, near) = touched("lanlan", -9);
        let mut near = near;
        near.segmentation = "lan'lan".into();
        let spans = plan(&mut model, &near);
        assert!(spans.iter().any(|s| s.key == "kan'kan" && s.start == 0 && s.end == 2));
        let (_, center) = touched("lanlan", 0);
        assert!(plan(&mut model, &center).is_empty());
        near.enable_quanpin_autocorrect_neighbor = false;
        assert!(plan(&mut model, &near).is_empty());
    }

    #[test]
    fn flow_spatial_touch_lifecycle_discards_stale_coordinates() {
        let (mut scheme, request) = touched("lan", -9);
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
    }

    #[test]
    fn flow_spatial_exact_selection_updates_statistics_without_storing_text() {
        let (_, request) = touched("lan", -5);
        let chosen = WordItem::new("lan", "蓝", 100, crate::types::CandidateSource::Database, "lan");
        let mut model = PersonalSpatial::default();
        for _ in 0..100 { model.learn(&request, &chosen, None, crate::time::Instant::now()); }
        assert_eq!(model.total(), 300);
        let rects = request.key_geometry.as_ref().unwrap().flow_rects().unwrap();
        assert!(model.offset(rects, usize::from(b'l' - b'a')).0 < -0.05);
        let mut corrected = chosen;
        corrected.corrected_from = "lan".into();
        model.learn(&request, &corrected, None, crate::time::Instant::now());
        assert_eq!(model.total(), 300);
    }

    #[test]
    fn flow_spatial_learns_intended_key_from_explicit_correction() {
        let (_, request) = touched("lan", -9);
        let mut chosen = WordItem::new("lan", "看", 100, crate::types::CandidateSource::Database, "kan");
        chosen.corrected_from = "lan".into();
        let mut model = PersonalSpatial::default();
        let now = crate::time::Instant::now();
        model.learn(&request, &chosen, None, now);
        assert_eq!(model.total(), 3);
        let bucket = model.buckets.back().unwrap();
        let k = usize::from(b'k' - b'a');
        let l = usize::from(b'l' - b'a');
        assert_eq!(bucket.keys[k].n, 1);
        assert_eq!(bucket.keys[l].n, 0);
        assert!(bucket.keys[k].sx > 0.5 && bucket.keys[k].sx < 0.6);
        // Same spelling without actual correction provenance is a completion, not a label.
        chosen.corrected_from.clear();
        model.learn(&request, &chosen, None, now);
        assert_eq!(model.total(), 3);
        chosen.corrected_from = "lan".into();
        chosen.fuzzy = true;
        model.learn(&request, &chosen, None, now);
        assert_eq!(model.total(), 3);
    }

    #[test]
    fn flow_spatial_learns_confirmed_backspace_retry_only_once() {
        let (mut scheme, _) = touched("nil", -9);
        let old = scheme.build_request();
        let now = crate::time::Instant::now();
        let retry = crate::touch::feedback::RetryTouch::capture(&old, now).unwrap();
        scheme.handle_key(SchemeKey::Backspace);
        scheme.set_pending_touch(Some(KeyTouch { dx: 0, dy: 0, copy: 0 }));
        scheme.handle_key(SchemeKey::Letter(b'o'));
        let request = scheme.build_request();
        // A retyped letter followed by valid full pinyin and final Han selection is required.
        // "nio" is not a complete valid reading for this candidate, so use a valid retry below.
        assert!(retry.label(&request, b"nih", now).is_none());
        let (mut scheme, _) = touched("lal", -9);
        let old = scheme.build_request();
        let retry = crate::touch::feedback::RetryTouch::capture(&old, now).unwrap();
        scheme.handle_key(SchemeKey::Backspace);
        scheme.set_pending_touch(Some(KeyTouch { dx: 0, dy: 0, copy: 0 }));
        scheme.handle_key(SchemeKey::Letter(b'o'));
        // "lao": l is not near o at this offset, hence the deleted sample must be rejected.
        let request = scheme.build_request();
        let chosen = WordItem::new("lao", "老", 100, crate::types::CandidateSource::Database, "lao");
        let mut model = PersonalSpatial::default();
        model.learn(&request, &chosen, Some(&retry), now);
        assert_eq!(model.total(), 3);
        let (mut scheme, _) = touched("jiu", 0);
        // Replace u by i, with the old tap near i.
        scheme.handle_key(SchemeKey::Backspace);
        scheme.set_pending_touch(Some(KeyTouch { dx: 9, dy: 0, copy: 0 }));
        scheme.handle_key(SchemeKey::Letter(b'u'));
        let retry = crate::touch::feedback::RetryTouch::capture(&scheme.build_request(), now).unwrap();
        scheme.handle_key(SchemeKey::Backspace);
        scheme.set_pending_touch(Some(KeyTouch { dx: 0, dy: 0, copy: 0 }));
        scheme.handle_key(SchemeKey::Letter(b'i'));
        let request = scheme.build_request();
        // "jii" has no complete canonical reading; do not infer a label.
        let invalid = WordItem::new("jii", "机", 100, crate::types::CandidateSource::Database, "ji");
        model.learn(&request, &invalid, Some(&retry), now);
        assert_eq!(model.total(), 3);
        let (mut scheme, _) = touched("shao", 0);
        scheme.handle_key(SchemeKey::Backspace);
        scheme.set_pending_touch(Some(KeyTouch { dx: -9, dy: 0, copy: 0 }));
        scheme.handle_key(SchemeKey::Letter(b'o'));
        let retry = crate::touch::feedback::RetryTouch::capture(&scheme.build_request(), now).unwrap();
        scheme.handle_key(SchemeKey::Backspace);
        scheme.set_pending_touch(Some(KeyTouch { dx: 0, dy: 0, copy: 0 }));
        scheme.handle_key(SchemeKey::Letter(b'i'));
        let request = scheme.build_request();
        let chosen = WordItem::new("shai", "晒", 100, crate::types::CandidateSource::Database, "shai");
        model.learn(&request, &chosen, Some(&retry), now);
        assert_eq!(model.total(), 8, "four correct taps plus one confirmed deleted neighbor");
        assert!(retry.label(&request, b"shai", now + std::time::Duration::from_secs(9)).is_none());
    }

    #[test]
    fn flow_spatial_engine_offers_short_correction_and_preserves_baseline() {
        let fixture = Fixture::new();
        fixture.insert("lan", "蓝", 10000).insert("kan", "看", 9000);
        let (_, near) = touched("lan", -9);
        let mut plain = near.clone();
        plain.key_geometry = None;
        plain.key_touches.clear();
        let mut engine = QuanpinEngine::new(&fixture.paths);
        let baseline = engine.query(&plain, None);
        let (_, center) = touched("lan", 0);
        assert_eq!(baseline, engine.query(&center, None));
        let corrected = engine.query(&near, None);
        assert_eq!(baseline.first().map(|r| &r.word), corrected.first().map(|r| &r.word));
        let row = corrected.iter().take(3).find(|r| r.word == "看").expect("边缘触点提供正确候选");
        assert_eq!(row.canonical_pinyin, "kan");
        assert_eq!(row.corrected_from, "lan");
        assert!(row.touch_supported);
        assert_eq!(baseline, engine.query(&plain, None));
    }
}
