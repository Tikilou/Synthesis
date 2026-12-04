// SPDX-License-Identifier: AGPL-3.0-only
use super::{LibrarySearchFields, song_matches_search_fields};
#[test]
fn prepared_matcher_preserves_previous_unicode_grammar() {
    use super::{LibraryQuery, search_term_matches};
    let f = LibrarySearchFields {
        title: "Étude Σ İ",
        folder: "/Musique/Jazz",
        smf_text: "Allegro école or",
        composer: "Chopin",
        group: "Œuvres",
        ..Default::default()
    };
    let terms = [
        "étude",
        "ÉTUDE",
        "Σ",
        "ος",
        "İ",
        "or",
        "-minor",
        "title:-",
        "unknown:-x",
        "title:İ",
        "-title:x",
        "group:œuvres",
        "folder:jazz",
        "composer:CHOPIN",
        "-",
        "x",
        "",
    ];
    for a in terms {
        for b in terms {
            for sep in [" ", " OR "] {
                let q = format!("{a}{sep}{b}");
                let expected = q
                    .split(" OR ")
                    .any(|c| c.split_whitespace().all(|t| search_term_matches(&f, t)));
                assert_eq!(LibraryQuery::parse(&q).matches(&f), expected, "{q:?}");
            }
        }
    }
}
#[test]
fn search_or_tokens_request_the_same_metadata_as_the_matcher() {
    use super::LibraryQuery;
    for q in ["or", "OR", "title:b OR or", "-or", "title:x or folder:y"] {
        assert!(LibraryQuery::parse(q).needs_metadata(false), "{q}");
        assert!(LibraryQuery::parse(q).needs_metadata(true), "{q}");
    }
    assert!(!LibraryQuery::parse("title:x OR folder:y").needs_metadata(false));
    assert!(!LibraryQuery::parse("folder:x OR folder:y").needs_metadata(true));
}

fn song_matches_search(title: &str, query: &str) -> bool {
    song_matches_search_fields(
        &LibrarySearchFields {
            title,
            ..LibrarySearchFields::default()
        },
        query,
    )
}

#[test]
fn query_terms_match_in_any_order() {
    assert!(song_matches_search("Moonlight Sonata", "sonata moonlight"));
}

#[test]
fn leading_dash_excludes_matching_words() {
    assert!(!song_matches_search(
        "Moonlight Easy Study",
        "moonlight -easy"
    ));
    assert!(song_matches_search(
        "Moonlight Hard Study",
        "moonlight -easy"
    ));
}

#[test]
fn search_is_case_insensitive_and_empty_search_matches_all() {
    assert!(song_matches_search("Moonlight Sonata", "MOONLIGHT"));
    assert!(song_matches_search("Moonlight Sonata", ""));
}

#[test]
fn field_queries_and_or_clauses_follow_documented_library_grammar() {
    let fields = LibrarySearchFields {
        title: "Moonlight Sonata",
        folder: "/music/classical",
        composer: "Ludwig van Beethoven",
        group: "Lessons/Scales",
        ..LibrarySearchFields::default()
    };
    assert!(song_matches_search_fields(
        &fields,
        "composer:beethoven OR composer:mozart -title:easy"
    ));
    assert!(song_matches_search_fields(
        &fields,
        "folder:classical title:sonata"
    ));
    assert!(!song_matches_search_fields(&fields, "composer:mozart"));
    assert!(!song_matches_search_fields(
        &fields,
        "composer:beethoven -folder:classical"
    ));
    assert!(!song_matches_search_fields(&fields, "artist:beethoven"));
    assert!(song_matches_search_fields(&fields, "group:scales"));
    assert!(song_matches_search_fields(&fields, "lessons"));
    assert!(!song_matches_search_fields(&fields, "group:arpeggios"));
}
