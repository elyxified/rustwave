use std::collections::HashSet;

use lastwave_core::artist_parser::{
    LANGUAGE_TOKENS, NEUTRAL_WORDS, VERSION_WORDS, normalize_for_match,
};
use lastwave_core::PlayableTrack;

/// Scores a candidate track against a desired (title, artist, duration_ms)
/// using LastWave's version-word penalty and duration gate rules.
pub fn score_track_candidate(
    query_title: &str,
    query_artist: &str,
    expected_duration_ms: u64,
    candidate: &PlayableTrack,
) -> i32 {
    let qt = normalize_for_match(query_title);
    let qa = normalize_for_match(query_artist);
    let ct = normalize_for_match(&candidate.title);
    let ca = normalize_for_match(&candidate.artist);

    if qt.is_empty() || ct.is_empty() {
        return i32::MIN / 2;
    }

    let mut score: i32 = 0;

    if ct == qt {
        score += 120;
    } else if ct.contains(&qt) || qt.contains(&ct) {
        score += 70;
    } else {
        let q_words: HashSet<&str> = qt.split_whitespace().collect();
        let c_words: HashSet<&str> = ct.split_whitespace().collect();
        let overlap = q_words.intersection(&c_words).count();
        score += (overlap as i32) * 18;
    }

    if !qa.is_empty() && !ca.is_empty() {
        if ca == qa {
            score += 90;
        } else if ca.contains(&qa) || qa.contains(&ca) {
            score += 55;
        } else {
            let qa_words: HashSet<&str> = qa.split_whitespace().collect();
            let ca_words: HashSet<&str> = ca.split_whitespace().collect();
            let overlap = qa_words.intersection(&ca_words).count();
            score += (overlap as i32) * 20;
        }
    }

    // Penalize unrequested version / language words in candidate title.
    let query_words: HashSet<&str> = qt.split_whitespace().collect();
    for word in ct.split_whitespace() {
        if NEUTRAL_WORDS.contains(&word) {
            continue;
        }
        if (VERSION_WORDS.contains(&word) || LANGUAGE_TOKENS.contains(&word))
            && !query_words.contains(word)
        {
            score -= 65;
        }
    }

    // Duration proximity bonus/penalty (+/- 8s ideal).
    if expected_duration_ms > 0 && candidate.duration_ms > 0 {
        let diff_s =
            (expected_duration_ms as i64 - candidate.duration_ms as i64).abs() / 1000;
        if diff_s <= 3 {
            score += 40;
        } else if diff_s <= 8 {
            score += 15;
        } else if diff_s > 25 {
            score -= 80;
        }
    }

    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_original_over_nightcore_remix() {
        let orig = PlayableTrack {
            duration_ms: 200_000,
            ..PlayableTrack::new("Blinding Lights", "The Weeknd")
        };
        let remix = PlayableTrack {
            duration_ms: 155_000,
            ..PlayableTrack::new("Blinding Lights (Slowed + Reverb Remix)", "DJ Test")
        };
        assert!(
            score_track_candidate("Blinding Lights", "The Weeknd", 200_000, &orig)
                > score_track_candidate("Blinding Lights", "The Weeknd", 200_000, &remix)
        );
    }
}
