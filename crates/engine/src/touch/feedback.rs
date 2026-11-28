//! Bounded, composition-local training labels for full pinyin.
//! No committed text, raw keystroke sequence or individual touches are persisted.
use std::sync::Arc;
use std::time::Duration;

use super::{KeyGeometry, KeyTouch};
use crate::time::Instant;
use crate::types::{QueryRequest, SchemeType};

const MAX_LENGTH: usize = 48;
const RETRY_WINDOW: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Alignment {
    /// One entry per actual tap. None means an extra tap, not a target character.
    pub(crate) intended: Vec<Option<u8>>,
    pub(crate) edits: usize,
}

/// Optimal string alignment with adjacent transpositions. A unique minimum-cost
/// path is required; ties (e.g. which of two identical taps was extra) are discarded.
/// Insertion/deletion never fabricate a touch; transposition maps each tap to the
/// letter it physically represents rather than training it as a spatial miss.
pub(crate) fn align(actual: &[u8], intended: &[u8]) -> Option<Alignment> {
    if actual.is_empty() || intended.is_empty()
        || actual.len() > MAX_LENGTH || intended.len() > MAX_LENGTH
        || !actual.iter().chain(intended).all(u8::is_ascii_lowercase)
    {
        return None;
    }
    if actual == intended {
        return Some(Alignment { intended: actual.iter().copied().map(Some).collect(), edits: 0 });
    }
    let cols = intended.len() + 1;
    let mut cost = vec![usize::MAX; (actual.len() + 1) * cols];
    let mut ways = vec![0u8; cost.len()];
    let mut steps = vec![0u8; cost.len()];
    cost[0] = 0;
    ways[0] = 1;
    for i in 0..=actual.len() {
        for j in 0..=intended.len() {
            if i == 0 && j == 0 { continue; }
            let index = i * cols + j;
            let mut best = usize::MAX;
            let mut count = 0u8;
            let mut step = 0u8;
            let mut consider = |pi: usize, pj: usize, add: usize, kind: u8| {
                let prior = pi * cols + pj;
                let value = cost[prior].saturating_add(add);
                if value < best {
                    best = value;
                    count = ways[prior];
                    step = kind;
                } else if value == best {
                    count = count.saturating_add(ways[prior]).min(2);
                }
            };
            if i > 0 && j > 0 {
                consider(i - 1, j - 1, usize::from(actual[i - 1] != intended[j - 1]), 1);
            }
            if i > 0 { consider(i - 1, j, 1, 2); }
            if j > 0 { consider(i, j - 1, 1, 3); }
            if i >= 2 && j >= 2 && actual[i - 2] != actual[i - 1]
                && actual[i - 2] == intended[j - 1] && actual[i - 1] == intended[j - 2]
            {
                consider(i - 2, j - 2, 1, 4);
            }
            cost[index] = best;
            ways[index] = count;
            steps[index] = step;
        }
    }
    let mut i = actual.len();
    let mut j = intended.len();
    let end = i * cols + j;
    let edits = cost[end];
    // More extensive differences are likely shorthand, completion or changed intent.
    if ways[end] != 1 || edits > 2 || edits * 3 > intended.len() { return None; }
    let mut mapped = vec![None; actual.len()];
    while i != 0 || j != 0 {
        match steps[i * cols + j] {
            1 => { mapped[i - 1] = Some(intended[j - 1]); i -= 1; j -= 1; }
            2 => { i -= 1; }
            3 => { j -= 1; }
            4 => {
                mapped[i - 2] = Some(intended[j - 1]);
                mapped[i - 1] = Some(intended[j - 2]);
                i -= 2;
                j -= 2;
            }
            _ => return None,
        }
    }
    Some(Alignment { intended: mapped, edits })
}

/// The last deleted letter of a non-empty composition. This is not a general
/// editor history. Kept only until selection, another edit, reset or expiry.
#[derive(Clone)]
pub(crate) struct RetryTouch {
    prefix: String,
    pressed: u8,
    touch: KeyTouch,
    geometry: Arc<KeyGeometry>,
    captured: Instant,
}

impl RetryTouch {
    pub(crate) fn capture(request: &QueryRequest, now: Instant) -> Option<Self> {
        let raw = request.raw_input.as_str();
        if request.scheme != SchemeType::Quanpin || raw.len() < 3
            || raw.len() > MAX_LENGTH || request.raw_input_with_cases != raw
            || !raw.bytes().all(|b| b.is_ascii_lowercase())
            || request.key_touches.len() != raw.len()
            || request.key_touches.iter().any(Option::is_none)
        { return None; }
        let geometry = Arc::clone(request.key_geometry.as_ref()?);
        geometry.flow_rects()?;
        Some(Self {
            prefix: raw[..raw.len() - 1].to_owned(),
            pressed: *raw.as_bytes().last()?,
            touch: (*request.key_touches.last()?)?,
            geometry,
            captured: now,
        })
    }

    pub(crate) fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.captured) > RETRY_WINDOW
    }

    /// Only an exact, fully selected, nearby single-letter replacement after
    /// backspace is eligible. The normal taps are trained separately.
    pub(crate) fn label(&self, request: &QueryRequest, target: &[u8], now: Instant)
        -> Option<(u8, u8, KeyTouch)>
    {
        let raw = request.raw_input.as_str();
        if self.expired(now) || raw.as_bytes() != target || !raw.starts_with(&self.prefix)
            || raw.len() != self.prefix.len() + 1
            || request.key_geometry.as_deref()? != self.geometry.as_ref()
        { return None; }
        let intended = *target.last()?;
        if intended == self.pressed { return None; }
        Some((self.pressed, intended, self.touch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_spatial_aligns_errors_without_inventing_touches() {
        assert_eq!(align(b"lan", b"kan").unwrap().intended,
            vec![Some(b'k'), Some(b'a'), Some(b'n')]);
        assert_eq!(align(b"jintain", b"jintian").unwrap().intended,
            b"jintain".iter().copied().map(Some).collect::<Vec<_>>());
        assert_eq!(align(b"niha", b"nihao").unwrap().intended,
            b"niha".iter().copied().map(Some).collect::<Vec<_>>());
        assert_eq!(align(b"nixhao", b"nihao").unwrap().intended,
            vec![Some(b'n'), Some(b'i'), None, Some(b'h'), Some(b'a'), Some(b'o')]);
        assert!(align(b"niih", b"nih").is_none(), "repeated tap ambiguity");
        assert!(align(b"wsm", b"weishenme").is_none(), "abbreviation");
        assert!(align(b"abc", b"xyz").is_none(), "changed intent");
    }
}
