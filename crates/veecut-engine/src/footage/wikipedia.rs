//! The English Wikipedia: what something is, and the pictures of its articles. An article about a
//! volcano shows that volcano, where a search for its name brings whatever has the word in it.
//! The files are those of Wikimedia Commons, with their licences.

use anyhow::Result;
use serde::Deserialize;

use super::commons::{self, Renamed};
use super::{Candidate, get_json};

const API: &str = "https://en.wikipedia.org/w/api.php";
/// The most articles one call tells the beginning of.
pub(crate) const AT_ONCE: usize = 20;

/// What the encyclopedia says of something.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Article {
    /// The words it was looked up with.
    pub asked: String,
    pub title: String,
    /// Its short description and first paragraphs.
    pub text: String,
    /// "File:..." of its first free picture.
    pub picture: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    query: Option<Query>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Query {
    normalized: Vec<Renamed>,
    redirects: Vec<Renamed>,
    pages: Vec<Page>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Page {
    title: String,
    missing: bool,
    /// Search rank; pages come back unordered.
    index: u32,
    pageimage: Option<String>,
    extract: Option<String>,
    description: Option<String>,
    pageprops: Option<Props>,
    images: Vec<File>,
}

/// Only there when the article is a list of things with one name.
#[derive(Deserialize)]
struct Props {
    disambiguation: Option<String>,
}

#[derive(Deserialize)]
struct File {
    title: String,
}

impl Query {
    /// The page for `title`: "egg as food" is "Egg as food", which leads to "Eggs as food".
    fn page(&self, title: &str) -> Option<&Page> {
        let follow = |title: &str, list: &[Renamed]| {
            let renamed = list.iter().find(|renamed| renamed.from == title);
            renamed.map_or_else(|| title.to_owned(), |renamed| renamed.to.clone())
        };
        let title = follow(&follow(title, &self.normalized), &self.redirects);
        self.pages.iter().find(|page| page.title == title)
    }
}

impl Page {
    fn article(&self, asked: &str) -> Option<Article> {
        let many = |props: &Props| props.disambiguation.is_some();
        if self.missing || self.pageprops.as_ref().is_some_and(many) {
            return None;
        }
        let text = [&self.description, &self.extract].map(|text| text.as_deref().unwrap_or(""));
        Some(Article {
            asked: asked.to_owned(),
            title: self.title.clone(),
            text: text.join(". "),
            picture: self.pageimage.as_ref().map(|name| format!("File:{name}")),
        })
    }
}

fn ask(more: &[(&str, &str)]) -> Result<Query> {
    let mut params = vec![
        ("action", "query"),
        ("format", "json"),
        ("formatversion", "2"),
        ("redirects", "1"),
    ];
    params.extend(more);
    let answer: Answer = get_json(API, &params, &[])?;
    Ok(answer.query.unwrap_or_default())
}

const TELLS: [(&str, &str); 7] = [
    ("prop", "pageimages|extracts|description|pageprops"),
    ("ppprop", "disambiguation"),
    ("piprop", "name"),
    ("pilicense", "free"),
    ("exintro", "1"),
    ("explaintext", "1"),
    ("exlimit", "20"),
];

/// The articles with these titles, at most [`AT_ONCE`]. One that does not exist is left out.
pub fn articles(titles: &[String]) -> Result<Vec<Article>> {
    let list = titles[..titles.len().min(AT_ONCE)].join("|");
    let query = ask(&[&TELLS[..], &[("pilimit", "20"), ("titles", &list)]].concat())?;
    let of = |title: &String| query.page(title)?.article(title);
    Ok(titles.iter().filter_map(of).collect())
}

/// The articles that a search for `words` finds, best first.
pub fn search(words: &str) -> Result<Vec<Article>> {
    let search = [
        ("generator", "search"),
        ("gsrsearch", words),
        ("gsrlimit", "5"),
        ("pilimit", "5"),
    ];
    let mut pages = ask(&[&TELLS[..], &search].concat())?.pages;
    pages.sort_by_key(|page| page.index);
    Ok(pages
        .iter()
        .filter_map(|page| page.article(words))
        .collect())
}

/// A picture for each title that has one: the first of the article, or the file itself for a
/// "File:..." of Wikimedia Commons.
pub fn pictures(titles: &[String]) -> Result<Vec<(String, Candidate)>> {
    let mut files: Vec<(String, String)> = Vec::new();
    let (named, articles): (Vec<&String>, Vec<&String>) =
        titles.iter().partition(|title| title.starts_with("File:"));
    files.extend(named.into_iter().map(|file| (file.clone(), file.clone())));
    for some in articles.chunks(50) {
        let list: Vec<&str> = some.iter().map(|title| title.as_str()).collect();
        let list = list.join("|");
        let query = ask(&[
            ("prop", "pageimages"),
            ("piprop", "name"),
            ("pilimit", "50"),
            ("pilicense", "free"),
            ("titles", &list),
        ])?;
        files.extend(some.iter().filter_map(|title| {
            let file = query.page(title)?.pageimage.as_ref()?;
            Some(((*title).clone(), format!("File:{file}")))
        }));
    }
    let names: Vec<String> = files.iter().map(|(_, file)| file.clone()).collect();
    let found = commons::files(&names)?;
    let of = |file: &String| found.iter().find(|(name, _)| name == file);
    let files = files.into_iter();
    Ok(files
        .filter_map(|(title, file)| Some((title, of(&file)?.1.clone().tidy())))
        .collect())
}

/// The free photos and films in the article with this title.
pub fn in_article(title: &str) -> Result<Vec<Candidate>> {
    /// Two calls; the articles of cities have hundreds.
    const MOST: usize = 100;
    let query = ask(&[("prop", "images"), ("imlimit", "300"), ("titles", title)])?;
    let shows = |name: &String| {
        let name = name.to_lowercase();
        [
            ".jpg", ".jpeg", ".png", ".webp", ".tif", ".tiff", ".webm", ".ogv",
        ]
        .iter()
        .any(|end| name.ends_with(end))
    };
    let files = query.pages.into_iter().flat_map(|page| page.images);
    let files = files.map(|file| file.title).filter(shows).take(MOST);
    let found = commons::files(&files.collect::<Vec<_>>())?;
    Ok(found.into_iter().map(|(_, c)| c.tidy()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A live answer (2026-12-25), trimmed.
    const ANSWER: &str = r#"{"batchcomplete":true,"query":{
      "normalized":[{"fromencoded":false,"from":"kapre","to":"Kapre"}],
      "redirects":[{"from":"Mayon Volcano","to":"Mayon"}],
      "pages":[
        {"pageid":1,"ns":0,"title":"Mayon","pageimage":"Mount_Mayon.jpg",
         "description":"Stratovolcano in Luzon, Philippines","extract":"Mayon is an active volcano."},
        {"pageid":2,"ns":0,"title":"Kapre","extract":"The kapre is a creature."},
        {"pageid":3,"ns":0,"title":"Mercury","pageprops":{"disambiguation":""},
         "extract":"Mercury most commonly refers to: Mercury (planet)"},
        {"ns":0,"title":"Nothing Of This","missing":true}]}}"#;

    #[test]
    fn an_article_comes_under_the_name_it_was_asked_for_and_a_list_of_names_is_none() {
        let query = serde_json::from_str::<Answer>(ANSWER).unwrap().query;
        let query = query.unwrap();
        let of = |title: &str| query.page(title)?.article(title);
        let mayon = of("Mayon Volcano").unwrap();
        assert_eq!(
            (mayon.asked.as_str(), mayon.title.as_str()),
            ("Mayon Volcano", "Mayon")
        );
        assert_eq!(mayon.picture.as_deref(), Some("File:Mount_Mayon.jpg"));
        assert!(
            mayon.text.contains("Philippines. Mayon is"),
            "{}",
            mayon.text
        );
        assert_eq!(of("kapre").unwrap().picture, None);
        for no in ["Mercury", "Nothing Of This", "Else"] {
            assert_eq!(of(no), None, "{no}");
        }
    }
}
