use std::collections::HashSet;

use lastwave_core::artist_parser::{
    LANGUAGE_TOKENS, NEUTRAL_WORDS, VERSION_WORDS, clean_song_title, normalize_for_match,
    primary_artist_name,
};
use lastwave_core::PlayableTrack;

const JUNK_TITLE_TERMS: &[&str] = &[
    "slowed",
    "reverb",
    "nightcore",
    "sped up",
    "8d audio",
    "bass boosted",
    "tiktok",
    "gameplay",
    "walkthrough",
    "trailer",
    "minecraft",
    "fortnite",
    "tv live",
    "1 hour",
    "mashup",
    "jukebox",
    "megamix",
    "nonstop",
    "all songs",
    "compilation",
];

/// Filters out common YouTube reupload/edit/compilation spam unless explicitly searched.
pub fn is_disallowed_music_title(title: &str, query: &str) -> bool {
    let lt = title.to_lowercase();
    let lq = query.to_lowercase();
    let query_wants_slowed_reverb = lq.contains("slowed") || lq.contains("reverb");
    JUNK_TITLE_TERMS.iter().any(|term| {
        if !lt.contains(term) {
            return false;
        }
        if lq.contains(term) {
            return false;
        }
        if query_wants_slowed_reverb && (*term == "slowed" || *term == "reverb") {
            return false;
        }
        true
    })
}

/// Fuzzy duplicate check matching `LastWave-Desktop-ref`'s radio filter:
/// catches "(Remastered)", "- Topic", and featured-artist variants of queued songs.
pub fn is_radio_duplicate(candidate: &PlayableTrack, queue: &[PlayableTrack]) -> bool {
    let c_key = candidate.queue_key();
    let c_title = normalize_for_match(&clean_song_title(&candidate.title));
    let c_artist = normalize_for_match(&primary_artist_name(&candidate.artist));

    for q in queue {
        if !candidate.video_id.is_empty() && candidate.video_id == q.video_id {
            return true;
        }
        if q.queue_key() == c_key {
            return true;
        }
        if c_title.is_empty() {
            continue;
        }
        let q_title = normalize_for_match(&clean_song_title(&q.title));
        if q_title.is_empty() {
            continue;
        }
        let title_match = if q_title == c_title {
            true
        } else {
            let q_words: HashSet<&str> = q_title.split_whitespace().collect();
            let c_words: HashSet<&str> = c_title.split_whitespace().collect();
            let inter = q_words.intersection(&c_words).count();
            let max_w = q_words.len().max(c_words.len()).max(1);
            (inter * 100) / max_w >= 85
        };
        if !title_match {
            continue;
        }
        let q_artist = normalize_for_match(&primary_artist_name(&q.artist));
        if c_artist.is_empty() || q_artist.is_empty() {
            continue;
        }
        if c_artist == q_artist || c_artist.contains(&q_artist) || q_artist.contains(&c_artist) {
            return true;
        }
    }
    false
}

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

    #[test]
    fn filters_junk_and_detects_radio_duplicates() {
        assert!(is_disallowed_music_title("Blinding Lights (Slowed + Reverb)", "blinding lights"));
        assert!(!is_disallowed_music_title("Blinding Lights (Slowed + Reverb)", "blinding lights slowed"));
        assert!(is_disallowed_music_title("Best Bollywood Nonstop Mashup Jukebox", ""));

        let q = vec![PlayableTrack::new("Oh Caroline", "The 1975")];
        let dup = PlayableTrack::new("Oh Caroline (Remastered 2024)", "The 1975 - Topic");
        let other = PlayableTrack::new("Robbers", "The 1975");
        assert!(is_radio_duplicate(&dup, &q));
        assert!(!is_radio_duplicate(&other, &q));
    }
}
