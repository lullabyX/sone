//! Finds tracks by the words in their title, version, artists and album. No I/O.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use super::sanitizer::SanitizedTrack;

/// Tracks per request. Playback waits for a request to finish, so keep it short.
pub const PAGE: u32 = 500;

/// How alike two words must be to count as the same word misspelled.
const NEAR: f64 = 0.8;

/// Where the next page starts, or `None` once `end` is reached. Counts
/// positions, not tracks received: Tidal leaves unavailable ones out of the
/// page but keeps them in the total.
pub fn next_offset(offset: u32, end: u32) -> Option<u32> {
    offset.checked_add(PAGE).filter(|next| *next < end)
}

/// One written word: the parts its punctuation separates, and those parts
/// joined, so that "AC/DC" is also "acdc".
struct Word {
    parts: Vec<String>,
    joined: String,
}

/// Comparable words: no case, Latin accents, apostrophes or punctuation. Marks
/// of other scripts stay, because there they make a different letter.
fn words(text: &str) -> Vec<Word> {
    let mut plain = String::new();
    // Trademark signs would decompose into letters. Lowercasing comes last,
    // because decomposing stylized letters can produce capitals.
    for c in text
        .replace(['\u{2122}', '\u{2120}'], " ")
        .nfkd()
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}' | '\'' | '\u{2019}'))
        .nfc()
        .flat_map(char::to_lowercase)
    {
        match c {
            // Letters that Unicode does not decompose.
            'ø' => plain.push('o'),
            'ł' => plain.push('l'),
            'đ' | 'ð' => plain.push('d'),
            'ħ' => plain.push('h'),
            'ı' => plain.push('i'),
            'þ' => plain.push_str("th"),
            'æ' => plain.push_str("ae"),
            'œ' => plain.push_str("oe"),
            'ß' => plain.push_str("ss"),
            'ς' => plain.push('σ'),
            _ => plain.push(c),
        }
    }
    plain
        .split_whitespace()
        .map(|word| {
            let parts: Vec<String> = word
                .split(|c: char| !(c.is_alphanumeric() || is_combining_mark(c)))
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect();
            Word {
                joined: parts.concat(),
                parts,
            }
        })
        .filter(|word| !word.parts.is_empty())
        .collect()
}

pub fn has_words(query: &str) -> bool {
    !words(query).is_empty()
}

/// Scripts written without spaces: Thai, Lao, Burmese, Khmer, Japanese, Chinese.
fn is_unspaced(c: char) -> bool {
    matches!(c,
        '\u{e00}'..='\u{eff}'
        | '\u{1000}'..='\u{109f}'
        | '\u{1780}'..='\u{17ff}'
        | '\u{3005}'..='\u{3007}'
        | '\u{3040}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{20000}'..='\u{3ffff}')
}

fn same(wanted: &str, has: &str) -> bool {
    wanted == has || (wanted.contains(is_unspaced) && has.contains(wanted))
}

fn similar(wanted: &str, has: &str) -> bool {
    same(wanted, has)
        || (wanted.chars().count() > 3
            && strsim::normalized_damerau_levenshtein(wanted, has) >= NEAR)
}

/// The tracks that match every word of `query`, in their original order. The
/// flag is false when none did and these only match similar spellings.
pub fn search<'a>(tracks: &'a [SanitizedTrack], query: &str) -> (Vec<&'a SanitizedTrack>, bool) {
    let wanted = words(query);
    if wanted.is_empty() {
        return (Vec::new(), true);
    }
    let candidates: Vec<(&SanitizedTrack, Vec<Word>)> = tracks
        .iter()
        .map(|t| {
            let version = t.version.as_deref().unwrap_or_default();
            let text = format!("{} {} {} {}", t.title, version, t.artist, t.album);
            (t, words(&text))
        })
        .collect();
    let matching = |alike: fn(&str, &str) -> bool| -> Vec<&'a SanitizedTrack> {
        candidates
            .iter()
            .filter(|(_, has)| {
                let found = |w: &str| {
                    has.iter()
                        .any(|h| alike(w, &h.joined) || h.parts.iter().any(|part| alike(w, part)))
                };
                wanted
                    .iter()
                    .all(|w| found(&w.joined) || w.parts.iter().all(|part| found(part)))
            })
            .map(|(t, _)| *t)
            .collect()
    };
    let exact = matching(same);
    if !exact.is_empty() {
        return (exact, true);
    }
    let near = matching(similar);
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
            version: None,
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
    fn versions_are_told_apart() {
        let acoustic = SanitizedTrack {
            version: Some("Acoustic".into()),
            ..track("Song", "a", "x")
        };
        let songs = [track("Song", "a", "x"), acoustic];
        assert_eq!(search(&songs, "song").0.len(), 2);
        let (hits, exact) = search(&songs, "song acoustic");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].version.as_deref(), Some("Acoustic"));
        assert!(exact);
    }

    #[test]
    fn punctuation_inside_a_name_is_optional() {
        for (artist, queries) in [
            ("AC/DC", ["acdc", "ac/dc", "ac dc"]),
            ("JAY-Z", ["jayz", "jay-z", "jay z"]),
            ("R.E.M.", ["rem", "r.e.m.", "R.E.M"]),
            ("blink-182", ["blink182", "blink-182", "blink 182"]),
            ("blink182", ["blink182", "blink-182", "BLINK182"]),
        ] {
            for query in queries {
                let songs = [track("t", artist, "x")];
                assert_eq!(found(&songs, query), (vec!["t".into()], true), "{query}");
            }
        }
    }

    #[test]
    fn letters_that_do_not_decompose_match_their_plain_spelling() {
        for (artist, query) in [
            ("MØ", "mo"),
            ("Røyksopp", "royksopp"),
            ("Michał", "michal"),
            ("Mötley Crüe", "motley crue"),
            ("Sigur Rós Ænima", "aenima"),
            ("Weiß", "weiss"),
            ("ΣΑΣ", "σας"),
        ] {
            let songs = [track("t", artist, "x")];
            assert_eq!(found(&songs, query), (vec!["t".into()], true), "{query}");
        }
    }

    #[test]
    fn part_of_a_name_matches_in_scripts_without_spaces() {
        let songs = [track("Lemon", "米津玄師", "x"), track("がんばれ", "b", "y")];
        assert_eq!(found(&songs, "米津"), (vec!["Lemon".into()], true));
        assert!(found(&songs, "かんば").0.is_empty());
        assert!(found(&songs, "lem").0.is_empty());
    }

    #[test]
    fn stylized_letters_and_trademark_signs_are_read_as_plain_text() {
        let songs = [track("𝐋𝐎𝐕𝐄", "a", "x"), track("Barbie™", "b", "y")];
        assert_eq!(found(&songs, "love"), (vec!["𝐋𝐎𝐕𝐄".into()], true));
        assert_eq!(found(&songs, "barbie"), (vec!["Barbie™".into()], true));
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
        assert_eq!(next_offset(0, 500), None);
        assert_eq!(next_offset(0, 501), Some(500));
        assert_eq!(next_offset(1000, 1429), None);
        assert_eq!(next_offset(0, 0), None);
    }
}
