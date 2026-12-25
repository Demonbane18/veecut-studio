//! Openverse (`api.openverse.org`): openly licensed pictures gathered from Flickr, museums and
//! other sites, and music and sounds from Jamendo, Freesound and Wikimedia Commons. Anonymous use
//! is limited to 20 results a page and a small hourly quota.

use anyhow::Result;
use serde::Deserialize;

use super::{Candidate, MediaKind, Provider, clip_text, encode, get_json, plain};

const API: &str = "https://api.openverse.org/v1/images/";
const AUDIO_API: &str = "https://api.openverse.org/v1/audio/";

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    results: Vec<Item>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

/// A picture or a sound.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Item {
    id: String,
    title: Option<String>,
    tags: Option<Vec<Tag>>,
    foreign_landing_url: Option<String>,
    url: Option<String>,
    thumbnail: Option<String>,
    creator: Option<String>,
    license: String,
    license_version: Option<String>,
    license_url: Option<String>,
    filetype: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    /// Sounds: milliseconds.
    duration: Option<f64>,
}

pub(super) fn search(query: &str, kind: Option<MediaKind>, count: usize) -> Result<Vec<Candidate>> {
    let size = count.min(20).to_string();
    let (kind, among) = match kind {
        Some(MediaKind::Video) => return Ok(Vec::new()),
        Some(MediaKind::Image) | None => return pictures(query, &size),
        Some(MediaKind::Sound) => (MediaKind::Sound, ("source", "freesound")),
        Some(MediaKind::Music) => (MediaKind::Music, ("category", "music")),
    };
    let page: Page = get_json(
        AUDIO_API,
        &[
            ("q", query),
            // Freesound's sounds have no category there.
            among,
            // Most tracks may not be used in a video that earns money. These need a credit at most.
            ("license", "cc0,pdm,by"),
            ("page_size", size.as_str()),
            ("mature", "false"),
            // Openverse opens every file first otherwise, which took it over a minute.
            ("filter_dead", "false"),
        ],
        &[],
    )?;
    Ok(page
        .results
        .iter()
        .filter_map(|i| sound(i, kind).map(|(c, _)| c))
        .collect())
}

fn pictures(query: &str, size: &str) -> Result<Vec<Candidate>> {
    let page: Page = get_json(
        API,
        &[("q", query), ("page_size", size), ("mature", "false")],
        &[],
    )?;
    Ok(page
        .results
        .iter()
        .filter_map(|i| candidate(i).map(|(c, _)| c))
        .collect())
}

pub(super) fn resolve(id: &str) -> Result<(Candidate, Vec<String>)> {
    if let Some((kind, id)) = MediaKind::of_audio(id) {
        let item: Item = get_json(&format!("{AUDIO_API}{}/", encode(id)), &[], &[])?;
        return sound(&item, kind)
            .ok_or_else(|| anyhow::anyhow!("Openverse has no sound file for {id}; pick another"));
    }
    let image: Item = get_json(&format!("{API}{}/", encode(id)), &[], &[])?;
    candidate(&image).ok_or_else(|| {
        anyhow::anyhow!("Openverse item {id} is not a jpg, png or webp picture; pick another")
    })
}

fn sound(i: &Item, kind: MediaKind) -> Option<(Candidate, Vec<String>)> {
    // Studio plays it from there before anybody fetches it.
    let url = super::nasa::https(i.url.as_ref().filter(|u| !u.is_empty())?);
    if i.id.is_empty() {
        return None;
    }
    let mut c = Candidate::new(Provider::Openverse, &kind.audio_id(&i.id), kind);
    describe(&mut c, i, "audio");
    c.thumb_url = url.clone();
    c.duration = i.duration.unwrap_or(0.0) / 1000.0;
    c.set_rights(&licence(i));
    Some((c, vec![url]))
}

/// What pictures and sounds have in common.
fn describe(c: &mut Candidate, i: &Item, kind: &str) {
    c.title = clip_text(&plain(i.title.as_deref().unwrap_or("Untitled")), 120);
    let tags = i.tags.iter().flatten().map(|tag| tag.name.as_str());
    c.about = tags.collect::<Vec<_>>().join(" ");
    c.page_url = i
        .foreign_landing_url
        .clone()
        .unwrap_or_else(|| format!("https://openverse.org/{kind}/{}", i.id));
    c.author = i.creator.as_deref().map(plain).filter(|a| !a.is_empty());
    c.license_url = i.license_url.clone();
}

/// Openverse writes CC licences as codes: "by", "by-sa", "cc0", "pdm", "by-nc"...
fn licence(i: &Item) -> String {
    if i.license.trim().is_empty() {
        return String::new();
    }
    format!(
        "cc {} {} {}",
        i.license,
        i.license_version.as_deref().unwrap_or(""),
        i.license_url.as_deref().unwrap_or("")
    )
}

fn candidate(i: &Item) -> Option<(Candidate, Vec<String>)> {
    let url = i.url.clone().filter(|u| !u.is_empty())?;
    // Unknown file types are usually jpg; svg and gif cannot be used as pictures.
    let ext = i
        .filetype
        .clone()
        .unwrap_or_else(|| "jpg".into())
        .to_lowercase();
    if !["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) || i.id.is_empty() {
        return None;
    }
    let mut c = Candidate::new(Provider::Openverse, &i.id, MediaKind::Image);
    describe(&mut c, i, "image");
    c.thumb_url = i.thumbnail.clone().unwrap_or_else(|| url.clone());
    c.width = i.width.unwrap_or(0);
    c.height = i.height.unwrap_or(0);
    c.set_rights(&licence(i));
    Some((c, vec![url]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented answer shape (api.openverse.org/v1/images/), trimmed.
    const SAMPLE: &str = r#"{"result_count":2,"page_count":1,"page_size":20,"page":1,"results":[
      {"id":"4bc43a04-ef46-4544-a0c1-63c63f56e276","title":"Dripping tap","indexed_on":"2020-04-19T00:00:00Z",
       "foreign_landing_url":"https://www.flickr.com/photos/someone/1234/","url":"https://live.staticflickr.com/1/1234_b.jpg",
       "creator":"Jane Doe","creator_url":"https://www.flickr.com/photos/someone","license":"by","license_version":"2.0",
       "license_url":"https://creativecommons.org/licenses/by/2.0/","provider":"flickr","source":"flickr","category":"photograph",
       "filesize":null,"filetype":"jpg","tags":[],"attribution":"\"Dripping tap\" by Jane Doe is licensed under CC BY 2.0.",
       "mature":false,"height":683,"width":1024,"thumbnail":"https://api.openverse.org/v1/images/4bc43a04-ef46-4544-a0c1-63c63f56e276/thumb/"},
      {"id":"aa","title":"Tap","foreign_landing_url":"https://example.org/tap","url":"https://example.org/tap.jpg","creator":"X",
       "license":"by-nc-sa","license_version":"4.0","license_url":"https://creativecommons.org/licenses/by-nc-sa/4.0/","filetype":null},
      {"id":"bb","title":"Drawing","url":"https://example.org/d.svg","license":"cc0","license_version":"1.0","filetype":"svg"},
      {"id":"cc","title":"Public","url":"https://example.org/p.png","license":"pdm","license_version":"1.0","filetype":"png"}
    ],"warnings":[]}"#;

    #[test]
    fn parses_results_and_licence_codes() {
        let page: Page = serde_json::from_str(SAMPLE).unwrap();
        let list: Vec<_> = page.results.iter().filter_map(candidate).collect();
        assert_eq!(list.len(), 3, "svg is skipped");
        let (by, files) = &list[0];
        assert_eq!(by.id, "openverse:4bc43a04-ef46-4544-a0c1-63c63f56e276");
        assert_eq!((by.license.as_str(), by.flag), ("CC BY 2.0", false));
        assert_eq!(by.page_url, "https://www.flickr.com/photos/someone/1234/");
        assert_eq!(by.author.as_deref(), Some("Jane Doe"));
        assert_eq!(files, &["https://live.staticflickr.com/1/1234_b.jpg"]);
        assert!(by.thumb_url.ends_with("/thumb/"));
        assert!(list[1].0.flag && list[1].0.license == "CC BY-NC-SA 4.0");
        assert_eq!(
            (list[2].0.license.as_str(), list[2].0.flag),
            ("public domain", false)
        );
    }

    /// A live answer (api.openverse.org/v1/audio/, 2026-12-24), trimmed.
    const TRACKS: &str = r#"{"result_count":240,"page_count":48,"page_size":5,"page":1,"results":[
      {"id":"5f7af4b0-3629-4345-83ae-9ca5bca2e9d9","title":"Intro","indexed_on":"2021-08-27T04:18:21Z",
       "foreign_landing_url":"https://www.jamendo.com/track/2185462","url":"https://prod-1.storage.jamendo.com/?trackid=2185462&format=mp32",
       "creator":"zero-project","license":"by","license_version":"3.0","license_url":"https://creativecommons.org/licenses/by/3.0/",
       "provider":"jamendo","source":"jamendo","category":"music","genres":["ambient"],"filesize":null,"filetype":"mp32","duration":222000},
      {"id":"80fade4a","title":"nuage","foreign_landing_url":"https://www.jamendo.com/track/1241611",
       "url":"https://prod-1.storage.jamendo.com/?trackid=1241611&format=mp32","creator":"thomas saliba","license":"by-sa","license_version":"3.0",
       "license_url":"https://creativecommons.org/licenses/by-sa/3.0/","category":"music","filetype":"mp32","duration":199000},
      {"id":"gone","title":"No file","license":"cc0","duration":1000}
    ]}"#;

    #[test]
    fn a_track_brings_its_credit_and_share_alike_music_is_flagged() {
        let page: Page = serde_json::from_str(TRACKS).unwrap();
        let list: Vec<_> = (page.results.iter())
            .filter_map(|i| sound(i, MediaKind::Music))
            .collect();
        assert_eq!(list.len(), 2, "a track without a file is of no use");
        let (by, files) = &list[0];
        assert_eq!(
            by.id,
            "openverse:music/5f7af4b0-3629-4345-83ae-9ca5bca2e9d9"
        );
        assert_eq!((by.kind, by.duration), (MediaKind::Music, 222.0));
        assert_eq!(
            files,
            &["https://prod-1.storage.jamendo.com/?trackid=2185462&format=mp32"]
        );
        assert_eq!((by.license.as_str(), by.flag), ("CC BY 3.0", false));
        let credit = by.source().credit.unwrap();
        for part in [
            "Intro",
            "zero-project",
            "CC BY 3.0",
            "jamendo.com/track/2185462",
            "mixed",
        ] {
            assert!(credit.contains(part), "{credit}");
        }
        let share_alike = &list[1].0;
        assert!(share_alike.flag);
        assert!(
            share_alike
                .flag_reason
                .as_ref()
                .unwrap()
                .contains("same licence")
        );
    }
}
