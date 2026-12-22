//! Finds tracks by the words in their title, artist and album. No I/O.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use super::sanitizer::SanitizedTrack;

/// The most Tidal returns in one request.
pub const PAGE: u32 = 2000;

/// How alike two words must be to count as the same word misspelled.
const NEAR: f64 = 0.8;

/// Where the next page starts, or `None` after the last one. Counts positions,
/// not tracks received: Tidal leaves unavailable ones out of the page but
/// keeps them in the total.
pub fn next_offset(offset: u32, total: u32) -> Option<u32> {
    offset.checked_add(PAGE).filter(|next| *next < total)
}

/// Comparable words: no case, Latin accents, apostrophes or punctuation. Marks
/// of other scripts stay, because there they make a different letter.
fn words(text: &str) -> Vec<String> {
    let plain: String = text
        .to_lowercase()
        .nfkd()
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}' | '\'' | '\u{2019}'))
        .collect();
    plain
        .split(|c: char| !(c.is_alphanumeric() || is_combining_mark(c)))
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn has_words(query: &str) -> bool {
    !words(query).is_empty()
}

/// The tracks that match every word of `query`, in their original order. The
/// flag is false when none did and these only match similar spellings.
pub fn search<'a>(tracks: &'a [SanitizedTrack], query: &str) -> (Vec<&'a SanitizedTrack>, bool) {
    let wanted = words(query);
    if wanted.is_empty() {
        return (Vec::new(), true);
    }
    let candidates: Vec<(&SanitizedTrack, Vec<String>)> = tracks
        .iter()
        .map(|t| (t, words(&format!("{} {} {}", t.title, t.artist, t.album))))
        .collect();
    let matching = |same: fn(&str, &str) -> bool| -> Vec<&'a SanitizedTrack> {
        candidates
            .iter()
            .filter(|(_, has)| wanted.iter().all(|w| has.iter().any(|h| same(w, h))))
            .map(|(t, _)| *t)
            .collect()
    };
    let exact = matching(|a, b| a == b);
    if !exact.is_empty() {
        return (exact, true);
    }
    let near = matching(|a, b| {
        a == b
            || (a.chars().count() > 3 && strsim::normalized_damerau_levenshtein(a, b) >= NEAR)
    });
    let nothing = near.is_empty();
    (near, nothing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str, album: &str) -> SanitizedTrack {
        SanitizedTrack {
            id: 1,
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration_seconds: 180,
            popularity: None,
        }
    }

    fn library() -> Vec<SanitizedTrack> {
        vec![
            track("Nasty", "Tinashe", "Quantum Baby"),
            track("Strobe", "deadmau5", "For Lack of a Better Name"),
            track("I\u{2019}d Rather Be Alone", "Tinashe", "333"),
            track("One More Time", "Daft Punk", "Discovery"),
            track("Halo", "Beyonc\u{e9}", "I Am"),
        ]
    }

    fn found(tracks: &[SanitizedTrack], query: &str) -> (Vec<String>, bool) {
        let (hits, exact) = search(tracks, query);
        (hits.iter().map(|t| t.title.clone()).collect(), exact)
    }

    #[test]
    fn finds_every_song_by_an_artist() {
        let (hits, exact) = found(&library(), "tinashe");
        assert_eq!(hits, ["Nasty", "I\u{2019}d Rather Be Alone"]);
        assert!(exact);
    }

    #[test]
    fn every_word_must_match() {
        assert_eq!(found(&library(), "tinashe strobe"), (vec![], true));
    }

    #[test]
    fn title_artist_and_album_all_count() {
        assert_eq!(found(&library(), "discovery daft").0, ["One More Time"]);
    }

    #[test]
    fn ignores_case_accents_and_punctuation() {
        assert_eq!(found(&library(), "BEYONCE").0, ["Halo"]);
        assert_eq!(
            found(&library(), "id rather be alone").0,
            ["I\u{2019}d Rather Be Alone"]
        );
    }

    #[test]
    fn a_near_match_is_marked() {
        let (hits, exact) = found(&library(), "tinasha");
        assert_eq!(hits.len(), 2);
        assert!(!exact);
    }

    #[test]
    fn near_matches_only_when_nothing_is_exact() {
        let songs = [track("SHOOK", "a", "x"), track("Shock", "b", "y")];
        assert_eq!(found(&songs, "shook"), (vec!["SHOOK".to_string()], true));
    }

    #[test]
    fn short_words_need_an_exact_match() {
        assert_eq!(found(&[track("One", "U3", "z")], "u2").0, Vec::<String>::new());
    }

    #[test]
    fn other_scripts_stay_distinct() {
        let songs = [track("\u{995}\u{9be}", "a", "x"), track("পূর্ণতা", "b", "y")];
        assert!(found(&songs, "\u{995}\u{9bf}").0.is_empty());
        assert_eq!(found(&songs, "পূর্ণতা").0, ["পূর্ণতা"]);
    }

    #[test]
    fn a_query_without_words_finds_nothing() {
        for query in ["", " ", "!!!"] {
            assert!(!has_words(query));
            assert!(found(&library(), query).0.is_empty());
        }
        assert!(has_words("u2"));
    }

    #[test]
    fn paging_ends_when_songs_are_missing() {
        assert_eq!(next_offset(0, 1429), None);
        assert_eq!(next_offset(0, 2001), Some(2000));
        assert_eq!(next_offset(2000, 2001), None);
        assert_eq!(next_offset(0, 0), None);
    }
}
