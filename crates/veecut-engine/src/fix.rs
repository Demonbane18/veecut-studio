//! The way out of something VeeCut could not finish by itself. The sentence beside it is for a
//! person and stays plain. How to do it differs by where they are, so each front end says that
//! itself: the command line adds a command, and Studio has a place for it.

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    /// More pictures or clips to show.
    Pictures,
    Music,
    /// The words of a song, with their times.
    Lyrics,
    /// Another picture in place of a found one.
    SwapFound,
    /// Nothing to do; why the search for pictures came up short.
    SearchFailed {
        why: Vec<String>,
    },
    /// A large word behind the head of the speaker.
    BigWord {
        at: f64,
        seconds: f64,
        word: String,
    },
    /// A picture that is paid for and still has to arrive.
    FetchPicture {
        job: String,
        project: String,
        at: f64,
    },
    /// The whole picture, with its sides filled.
    ShowWhole,
    /// The same edit, once for each recording.
    OneByOne {
        files: Vec<String>,
    },
    Podcast,
    PickVoice,
    RecordMyVoice,
    /// A key of the person's own, by its name.
    Key {
        name: &'static str,
    },
    Relink,
}

/// An error in words for a person, with the way out.
#[derive(Clone, Debug)]
pub struct Stuck {
    pub says: String,
    pub fix: Fix,
}

impl Stuck {
    pub fn new(says: impl Into<String>, fix: Fix) -> Self {
        let says = says.into();
        Self { says, fix }
    }
}

impl fmt::Display for Stuck {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.says)
    }
}

impl std::error::Error for Stuck {}
