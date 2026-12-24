//! Wikimedia Commons through the MediaWiki API. Every file has its own licence in
//! `extmetadata`; pictures download as a 2560-pixel rendition, videos as a 720p–1080p
//! transcode when one exists, sounds as MP3.

use std::collections::HashMap;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use super::{Candidate, MediaKind, Provider, clip_text, get_json, plain};

const API: &str = "https://commons.wikimedia.org/w/api.php";
const META: &str = "ObjectName|Artist|LicenseShortName|LicenseUrl|License|UsageTerms|NonFree";
/// Commons gives a TIFF, as museums and libraries upload, as a JPEG of the size asked for.
const TIFF: &str = "image/tiff";
const IMAGE_MIMES: [&str; 4] = ["image/jpeg", "image/png", "image/webp", TIFF];

#[derive(Deserialize)]
struct Answer {
    query: Option<Query>,
    /// The API reports problems in the body with HTTP 200, for example "search is too busy".
    error: Option<ApiError>,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    code: String,
    #[serde(default)]
    info: String,
}

#[derive(Deserialize)]
struct Query {
    #[serde(default)]
    pages: Vec<Page>,
}

#[derive(Deserialize)]
struct Page {
    pageid: Option<u64>,
    #[serde(default)]
    title: String,
    /// Search rank; pages come back unordered.
    #[serde(default)]
    index: u32,
    #[serde(default)]
    imageinfo: Vec<Info>,
    #[serde(default)]
    videoinfo: Vec<VideoInfo>,
}

#[derive(Deserialize)]
struct Info {
    #[serde(default)]
    url: String,
    #[serde(default)]
    descriptionurl: String,
    thumburl: Option<String>,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    mime: String,
    duration: Option<f64>,
    #[serde(default)]
    extmetadata: HashMap<String, Meta>,
}

#[derive(Deserialize)]
struct Meta {
    value: Value,
}

#[derive(Deserialize)]
struct VideoInfo {
    #[serde(default)]
    derivatives: Vec<Derivative>,
}

#[derive(Deserialize)]
struct Derivative {
    src: String,
    #[serde(default)]
    height: u32,
    transcodekey: Option<String>,
}

fn base(width: &str) -> Vec<(&str, &str)> {
    vec![
        ("action", "query"),
        ("format", "json"),
        ("formatversion", "2"),
        ("prop", "imageinfo|videoinfo"),
        ("iiprop", "url|size|mime|extmetadata"),
        ("iiextmetadatafilter", META),
        ("iiurlwidth", width),
        ("viprop", "derivatives"),
    ]
}

/// Spoken words, of which Commons has millions: `En-us-door.ogg`, `LL-Q1860 (eng)-Name-door.wav`.
static SPOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^File:(LL-Q|[A-Z][a-z]{1,2}(-[a-z]+)*-)").unwrap());

/// Songs are longer than this and sound effects shorter, in seconds.
const SONG: f64 = 40.0;

fn sounds(query: &str, kind: MediaKind, count: usize) -> Result<Vec<Candidate>> {
    let text = format!("{query} filetype:audio");
    // Most of what comes back is of the other kind or under another licence.
    let limit = (count * 5).min(40).to_string();
    let mut params = base("330");
    params.extend([
        ("generator", "search"),
        ("gsrsearch", text.as_str()),
        ("gsrnamespace", "6"),
        ("gsrlimit", limit.as_str()),
    ]);
    let mut pages = ask(&params)?.query.map(|q| q.pages).unwrap_or_default();
    pages.sort_by_key(|p| p.index);
    pages.retain(|p| !SPOKEN.is_match(&p.title));
    Ok(pages
        .into_iter()
        .filter_map(|p| candidate(p, Some(kind)))
        .map(|(c, _)| c)
        .filter(|c| (c.duration >= SONG) == (kind == MediaKind::Music) && !c.flag)
        .take(count)
        .collect())
}

pub(super) fn search(query: &str, kind: Option<MediaKind>, count: usize) -> Result<Vec<Candidate>> {
    if let Some(kind) = kind.filter(|k| k.is_audio()) {
        return sounds(query, kind, count);
    }
    let kinds = match kind {
        Some(k) => vec![k],
        None => vec![MediaKind::Image, MediaKind::Video],
    };
    let mut out = Vec::new();
    for k in &kinds {
        let filter = match k {
            MediaKind::Image => "filetype:bitmap",
            _ => "filetype:video",
        };
        let text = format!("{query} {filter}");
        let limit = count.div_ceil(kinds.len()).max(1).to_string();
        let mut params = base("330");
        params.extend([
            ("generator", "search"),
            ("gsrsearch", text.as_str()),
            ("gsrnamespace", "6"),
            ("gsrlimit", limit.as_str()),
        ]);
        let answer = ask(&params)?;
        out.extend(parse(answer).into_iter().map(|(c, _)| c));
    }
    Ok(out)
}

pub(super) fn resolve(id: &str) -> Result<(Candidate, Vec<String>)> {
    let (audio, id) = match MediaKind::of_audio(id) {
        Some((kind, id)) => (Some(kind), id),
        None => (None, id),
    };
    let mut params = base("2560");
    params.push(("pageids", id));
    let pages = ask(&params)?.query.map(|q| q.pages).unwrap_or_default();
    pages
        .into_iter()
        .find_map(|page| candidate(page, audio))
        .with_context(|| format!("Wikimedia Commons has no usable file with page id {id}"))
}

const WIKIPEDIA: &str = "https://en.wikipedia.org/w/api.php";

#[derive(Deserialize)]
struct Articles {
    query: Option<ArticleQuery>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ArticleQuery {
    normalized: Vec<Renamed>,
    redirects: Vec<Renamed>,
    pages: Vec<Article>,
}

/// "egg as food" is "Egg as food", and that leads to "Eggs as food".
#[derive(Deserialize)]
struct Renamed {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct Article {
    title: String,
    /// The file name of its first picture, only when its licence is free.
    pageimage: Option<String>,
}

/// The first picture of each article of the English Wikipedia, at most 50 of them, as candidates
/// with the title that was asked for. Two calls, however many there are. An article that does not
/// exist or has no photo is left out.
pub(super) fn of_articles(titles: &[String]) -> Result<Vec<(String, Candidate)>> {
    let list = titles.join("|");
    let answer: Articles = get_json(
        WIKIPEDIA,
        &[
            ("action", "query"),
            ("format", "json"),
            ("formatversion", "2"),
            ("redirects", "1"),
            ("prop", "pageimages"),
            ("piprop", "name"),
            ("pilimit", "50"),
            ("pilicense", "free"),
            ("titles", &list),
        ],
        &[],
    )?;
    let files = first_pictures(answer.query.unwrap_or_default(), titles);
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<String> = files
        .iter()
        .map(|(_, file)| format!("File:{file}"))
        .collect();
    let names = names.join("|");
    let mut params = base("330");
    params.push(("titles", &names));
    let pages = ask(&params)?.query.map(|q| q.pages).unwrap_or_default();
    let found: Vec<(String, Candidate)> = (pages.into_iter())
        .filter_map(|page| {
            let file = page.title.trim_start_matches("File:").replace(' ', "_");
            Some((file, candidate(page, None)?.0))
        })
        .collect();
    let of = |file: &String| found.iter().find(|(name, _)| name == file);
    let files = files.into_iter();
    Ok(files
        .filter_map(|(title, file)| Some((title, of(&file)?.1.clone())))
        .collect())
}

/// The file of each of `titles` that has one.
fn first_pictures(answer: ArticleQuery, titles: &[String]) -> Vec<(String, String)> {
    let follow = |title: &str, list: &[Renamed]| {
        let renamed = list.iter().find(|renamed| renamed.from == title);
        renamed.map_or_else(|| title.to_owned(), |renamed| renamed.to.clone())
    };
    (titles.iter())
        .filter_map(|title| {
            let page = follow(&follow(title, &answer.normalized), &answer.redirects);
            let page = answer.pages.iter().find(|found| found.title == page)?;
            Some((title.clone(), page.pageimage.clone()?))
        })
        .collect()
}

/// One API call; a busy search is retried once after a short pause.
fn ask(params: &[(&str, &str)]) -> Result<Answer> {
    let mut answer: Answer = get_json(API, params, &[])?;
    if answer
        .error
        .as_ref()
        .is_some_and(|e| e.code == "cirrussearch-too-busy-error")
    {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        answer = get_json(API, params, &[])?;
    }
    match answer.error {
        Some(e) => anyhow::bail!("Wikimedia Commons said: {} ({})", e.info, e.code),
        None => Ok(answer),
    }
}

/// Candidates in search order, with their downloads best first.
fn parse(answer: Answer) -> Vec<(Candidate, Vec<String>)> {
    let mut pages = answer.query.map(|q| q.pages).unwrap_or_default();
    pages.sort_by_key(|p| p.index);
    pages
        .into_iter()
        .filter_map(|page| candidate(page, None))
        .collect()
}

/// `audio` is what a sound was asked for as; without it only pictures and videos are candidates.
fn candidate(page: Page, audio: Option<MediaKind>) -> Option<(Candidate, Vec<String>)> {
    let id = page.pageid?;
    let info = page.imageinfo.into_iter().next()?;
    let heard =
        info.mime.starts_with("audio/") || (info.mime == "application/ogg" && info.width == 0);
    let kind = if let Some(kind) = audio {
        heard.then_some(kind)?
    } else if IMAGE_MIMES.contains(&info.mime.as_str()) {
        MediaKind::Image
    } else if info.mime.starts_with("video/") || info.mime == "application/ogg" {
        MediaKind::Video
    } else {
        return None;
    };
    let meta = |key: &str| {
        info.extmetadata
            .get(key)
            .map(|m| match &m.value {
                Value::String(s) => plain(s),
                other => other.to_string(),
            })
            .unwrap_or_default()
    };
    let id = match audio {
        Some(kind) => kind.audio_id(&id.to_string()),
        None => id.to_string(),
    };
    let mut c = Candidate::new(Provider::Commons, &id, kind);
    let name = page.title.trim_start_matches("File:");
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    c.title = clip_text(
        &Some(meta("ObjectName"))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| stem.to_string()),
        120,
    );
    c.page_url = info.descriptionurl.clone();
    c.thumb_url = info.thumburl.clone().unwrap_or_default();
    c.width = info.width;
    c.height = info.height;
    c.duration = info.duration.unwrap_or(0.0);
    c.author = Some(clip_text(&meta("Artist"), 120)).filter(|a| !a.is_empty());
    let url = meta("LicenseUrl");
    c.license_url = Some(url.clone()).filter(|u| !u.is_empty());
    let nonfree = if meta("NonFree") == "true" {
        " nonfree"
    } else {
        ""
    };
    c.set_rights(&format!(
        "{} {} {url}{nonfree}",
        meta("LicenseShortName"),
        meta("License")
    ));
    let downloads = match kind {
        MediaKind::Music | MediaKind::Sound => {
            let mp3 = |d: &&Derivative| d.transcodekey.as_deref() == Some("mp3");
            let made = page
                .videoinfo
                .iter()
                .flat_map(|v| &v.derivatives)
                .filter(mp3);
            // The upload itself can be a WAV of 300 MB.
            let files: Vec<String> = made
                .map(|d| d.src.clone())
                .chain([info.url.clone()])
                .collect();
            c.thumb_url = files[0].clone();
            files
        }
        // Above 2560 pixels wide `thumburl` is a 2560 rendition; below it is the file itself.
        MediaKind::Image => {
            let own = (info.mime != TIFF).then_some(&info.url);
            info.thumburl.iter().chain(own).cloned().collect()
        }
        MediaKind::Video => {
            let transcode = |d: &&Derivative| {
                d.transcodekey
                    .as_deref()
                    .is_some_and(|k| k.ends_with("vp9.webm"))
            };
            let mut good: Vec<&Derivative> = page
                .videoinfo
                .iter()
                .flat_map(|v| &v.derivatives)
                .filter(transcode)
                .collect();
            good.sort_by_key(|d| {
                (
                    !(720..=1080).contains(&d.height),
                    if d.height < 720 {
                        1080 - d.height
                    } else {
                        d.height
                    },
                )
            });
            let (hd, low): (Vec<_>, Vec<_>) = good
                .into_iter()
                .partition(|d| d.height >= 720 && d.height <= 1080);
            let mut list: Vec<String> = hd.iter().map(|d| d.src.clone()).collect();
            list.extend(low.iter().filter(|d| d.height < 720).map(|d| d.src.clone()));
            list.push(info.url.clone());
            list
        }
    };
    Some((c, downloads))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A live answer (en.wikipedia.org, 2026-12-25), trimmed.
    const ARTICLES: &str = r#"{"batchcomplete":true,"query":{
      "normalized":[{"fromencoded":false,"from":"kapre","to":"Kapre"}],
      "redirects":[{"from":"Key (lock)","to":"Lock and key"}],
      "pages":[
        {"pageid":172336,"ns":0,"title":"Lock and key","pageimage":"Standard-lock-key.jpg"},
        {"pageid":2,"ns":0,"title":"Kapre"},
        {"pageid":3,"ns":0,"title":"Wallet","pageimage":"Wallet.jpg"},
        {"ns":0,"title":"Nothing Of This","missing":true}]}}"#;

    #[test]
    fn an_article_gives_its_first_picture_under_the_name_it_was_asked_for() {
        let answer: Articles = serde_json::from_str(ARTICLES).unwrap();
        let titles = ["Wallet", "Key (lock)", "kapre", "Nothing Of This"].map(str::to_owned);
        let files = first_pictures(answer.query.unwrap(), &titles);
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            files,
            [
                pair("Wallet", "Wallet.jpg"),
                pair("Key (lock)", "Standard-lock-key.jpg")
            ]
        );
    }

    /// Excerpt of live answers (2026-10-29), trimmed.
    const SAMPLE: &str = r#"{"batchcomplete":true,"query":{"pages":[
      {"pageid":151478344,"ns":6,"title":"File:Aurora and perseids.jpg","index":2,"imagerepository":"local",
       "imageinfo":[{"size":23554936,"width":5978,"height":3977,
         "thumburl":"https://upload.wikimedia.org/wikipedia/commons/thumb/3/31/Aurora_and_perseids.jpg/330px-Aurora_and_perseids.jpg",
         "url":"https://upload.wikimedia.org/wikipedia/commons/3/31/Aurora_and_perseids.jpg",
         "descriptionurl":"https://commons.wikimedia.org/wiki/File:Aurora_and_perseids.jpg","mime":"image/jpeg",
         "extmetadata":{"ObjectName":{"value":"Aurora and perseids","source":"mediawiki-metadata"},
           "Artist":{"value":"<a href=\"//commons.wikimedia.org/wiki/User:Stephan_Sprinz\" title=\"User:Stephan Sprinz\">Stephan Sprinz</a>","source":"commons-desc-page"},
           "LicenseShortName":{"value":"CC BY 4.0"},"LicenseUrl":{"value":"https://creativecommons.org/licenses/by/4.0"},
           "License":{"value":"cc-by-4.0"}}}]},
      {"pageid":1234235,"ns":6,"title":"File:Aurora borealis over Eielson Air Force Base, Alaska.jpg","index":1,
       "imageinfo":[{"width":3008,"height":1960,"thumburl":"https://upload.wikimedia.org/t.jpg","url":"https://upload.wikimedia.org/o.jpg",
         "descriptionurl":"https://commons.wikimedia.org/wiki/File:Aurora_borealis_over_Eielson_Air_Force_Base,_Alaska.jpg","mime":"image/jpeg",
         "extmetadata":{"Artist":{"value":"<a href=\"//commons.wikimedia.org/wiki/United_States_Air_Force\">United States Air Force</a> photo by Senior Airman Joshua Strang"},
           "LicenseShortName":{"value":"Public domain"},"License":{"value":"pd"}}}]},
      {"pageid":5,"title":"File:Logo.jpg","index":3,
       "imageinfo":[{"width":300,"height":300,"url":"https://upload.wikimedia.org/l.jpg","descriptionurl":"https://commons.wikimedia.org/wiki/File:Logo.jpg","mime":"image/jpeg",
         "extmetadata":{"LicenseShortName":{"value":"Fair use"},"NonFree":{"value":"true"}}}]},
      {"pageid":6,"title":"File:Bowl.tif","index":6,"imageinfo":[{"width":6478,"height":4266,"mime":"image/tiff",
         "thumburl":"https://upload.wikimedia.org/2560px-Bowl.tif.jpg","url":"https://upload.wikimedia.org/Bowl.tif","descriptionurl":"y",
         "extmetadata":{"LicenseShortName":{"value":"CC0"}}}]},
      {"pageid":7,"title":"File:Diagram.svg","index":4,"imageinfo":[{"mime":"image/svg+xml","url":"x","descriptionurl":"y"}]},
      {"pageid":9,"title":"File:Launch Replays of the Antares 230 Rocket with Cygnus.webm","index":5,
       "imageinfo":[{"width":1920,"height":1080,"duration":437.741,"thumburl":"https://upload.wikimedia.org/v.jpg",
         "url":"https://upload.wikimedia.org/wikipedia/commons/a/ab/Launch.webm","descriptionurl":"https://commons.wikimedia.org/wiki/File:Launch.webm","mime":"video/webm",
         "extmetadata":{"LicenseShortName":{"value":"Public domain"},"Artist":{"value":"NASA"}}}],
       "videoinfo":[{"derivatives":[
         {"src":"https://upload.wikimedia.org/wikipedia/commons/a/ab/Launch.webm","type":"video/webm","width":1920,"height":1080},
         {"src":"https://upload.wikimedia.org/t/Launch.webm.240p.vp9.webm","type":"video/webm","width":426,"height":240,"transcodekey":"240p.vp9.webm"},
         {"src":"https://upload.wikimedia.org/t/Launch.webm.360p.mpeg4.mov","type":"video/quicktime","width":640,"height":360,"transcodekey":"360p.mpeg4.mov"},
         {"src":"https://upload.wikimedia.org/t/Launch.webm.1080p.vp9.webm","type":"video/webm","width":1920,"height":1080,"transcodekey":"1080p.vp9.webm"},
         {"src":"https://upload.wikimedia.org/t/Launch.webm.720p.vp9.webm","type":"video/webm","width":1280,"height":720,"transcodekey":"720p.vp9.webm"}]}]}
    ]}}"#;

    #[test]
    fn parses_search_in_rank_order_with_licences() {
        let list = parse(serde_json::from_str(SAMPLE).unwrap());
        let ids: Vec<_> = list.iter().map(|(c, _)| c.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "commons:1234235",
                "commons:151478344",
                "commons:5",
                "commons:9",
                "commons:6"
            ],
            "svg skipped"
        );
        assert_eq!(
            list[4].1,
            ["https://upload.wikimedia.org/2560px-Bowl.tif.jpg"],
            "a TIFF only as the JPEG of it"
        );

        let (pd, pd_files) = &list[0];
        assert_eq!(pd.license, "public domain");
        assert!(!pd.flag);
        assert_eq!(
            pd.title, "Aurora borealis over Eielson Air Force Base, Alaska",
            "file name without extension"
        );
        assert_eq!(
            pd.author.as_deref(),
            Some("United States Air Force photo by Senior Airman Joshua Strang")
        );
        assert_eq!(
            pd_files,
            &[
                "https://upload.wikimedia.org/t.jpg",
                "https://upload.wikimedia.org/o.jpg"
            ]
        );

        let (by, _) = &list[1];
        assert_eq!((by.license.as_str(), by.flag), ("CC BY 4.0", false));
        assert_eq!(by.author.as_deref(), Some("Stephan Sprinz"));
        assert_eq!(
            by.license_url.as_deref(),
            Some("https://creativecommons.org/licenses/by/4.0")
        );
        assert_eq!((by.width, by.height), (5978, 3977));

        let (fair, _) = &list[2];
        assert!(fair.flag && fair.license == "fair use");

        let (video, files) = &list[3];
        assert_eq!(video.kind, MediaKind::Video);
        assert!((video.duration - 437.741).abs() < 1e-9);
        assert_eq!(
            files,
            &[
                "https://upload.wikimedia.org/t/Launch.webm.720p.vp9.webm",
                "https://upload.wikimedia.org/t/Launch.webm.1080p.vp9.webm",
                "https://upload.wikimedia.org/t/Launch.webm.240p.vp9.webm",
                "https://upload.wikimedia.org/wikipedia/commons/a/ab/Launch.webm",
            ]
        );
    }

    /// Excerpt of live answers (2026-12-24), trimmed: a sound, a spoken word, a song and a film.
    const SOUNDS: &str = r#"{"query":{"pages":[
      {"pageid":3,"title":"File:Door handle creaking.ogg","index":2,"imageinfo":[{"url":"https://upload.wikimedia.org/c/Door.ogg",
        "descriptionurl":"https://commons.wikimedia.org/wiki/File:Door_handle_creaking.ogg","width":0,"height":0,"mime":"application/ogg","duration":5.09,
        "extmetadata":{"LicenseShortName":{"value":"Public domain"},"License":{"value":"pd"},"Artist":{"value":"stephan"}}}],
        "videoinfo":[{"derivatives":[{"src":"https://upload.wikimedia.org/t/Door.ogg.mp3","transcodekey":"mp3"}]}]},
      {"pageid":4,"title":"File:Ru-door.ogg","index":1,"imageinfo":[{"url":"https://upload.wikimedia.org/c/Ru.ogg","mime":"application/ogg","duration":1.1,
        "extmetadata":{"LicenseShortName":{"value":"CC BY 3.0"}}}]},
      {"pageid":5,"title":"File:A film.webm","index":3,"imageinfo":[{"url":"https://upload.wikimedia.org/c/A.webm","width":640,"height":360,"mime":"video/webm","duration":9.0,
        "extmetadata":{"LicenseShortName":{"value":"CC0"}}}]}
    ]}}"#;

    #[test]
    fn a_sound_is_found_as_what_it_was_asked_for_and_pictures_stay_apart() {
        let pages = || {
            let answer: Answer = serde_json::from_str(SOUNDS).unwrap();
            answer.query.unwrap().pages
        };
        let sounds: Vec<_> = pages()
            .into_iter()
            .filter(|p| !SPOKEN.is_match(&p.title))
            .filter_map(|p| candidate(p, Some(MediaKind::Sound)))
            .collect();
        assert_eq!(
            sounds.len(),
            1,
            "a spoken word is no sound effect, a film no sound"
        );
        let (door, files) = &sounds[0];
        assert_eq!(
            (door.id.as_str(), door.kind),
            ("commons:sound/3", MediaKind::Sound)
        );
        assert_eq!(files[0], "https://upload.wikimedia.org/t/Door.ogg.mp3");
        assert_eq!(files.len(), 2);
        assert!(!door.flag);
        assert_eq!(
            MediaKind::of_audio("sound/3"),
            Some((MediaKind::Sound, "3"))
        );
        // `None` is pictures and videos, as before.
        let seen: Vec<_> = pages()
            .into_iter()
            .filter_map(|p| candidate(p, None))
            .collect();
        assert!(seen.iter().any(|(c, _)| c.id == "commons:5"));
        assert!(SPOKEN.is_match("File:LL-Q1860 (eng)-Vealhurl-door.wav"));
        assert!(SPOKEN.is_match("File:En-us-door.ogg"));
        assert!(!SPOKEN.is_match("File:Rain-soaked street.ogg"));
    }
}
