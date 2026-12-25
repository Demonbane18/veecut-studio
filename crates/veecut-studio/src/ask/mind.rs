//! What the prompt box knows without an agent: the best next steps for this edit, and what typed
//! words mean. Both come from the engine's list of simple edits and are worked out on a thread of
//! their own, because they read the words and the loudness saved beside the project.
use std::sync::Arc;

use veecut_engine::{
    actions::{self, Action, Group, InputKind, Match, Open, Paid, Scene, Suggestion},
    generate::Stop,
};

use super::super::*;
use super::orders::{self, Order};
use crate::notes::{Step, Thing, What};

/// As many next steps as the open box can show.
const SUGGESTIONS: usize = 8;

/// What a question is about. The same one is asked once.
#[derive(Clone, Debug, Default, PartialEq)]
struct About {
    /// The project and its revision.
    edit: (u64, u64),
    /// Goes up when the loudness of its recordings was measured.
    measured: u32,
    at: f64,
    selection: Vec<String>,
    words: String,
}

struct Question {
    about: About,
    ws: Workspace,
    file: PathBuf,
    project: Arc<Project>,
}

#[derive(Default)]
pub(in crate::app) struct Answer {
    about: About,
    suggestions: Vec<Suggestion>,
    /// What the words ask for, all of it. Empty when an agent has to read them.
    pub matches: Vec<Match>,
    /// What comes after that: the button the request ends with.
    pub then: Option<Order>,
    /// The request once for each place it could mean, latest first, when words in it are said more
    /// than once.
    pub places: Vec<(f64, Vec<Match>)>,
    /// What VeeCut could do of a longer request.
    pub part: Vec<Match>,
    /// What Higgsfield could make of them, for credits. Sending them opens its form.
    pub paid: Option<Paid>,
    /// What comes closest when it can do none of it.
    pub near: Near,
}

/// What comes closest to words VeeCut did not understand.
#[derive(Default)]
pub(in crate::app) struct Near {
    /// Why it does not do that, when it knows.
    pub why: Option<String>,
    /// The words have to change first: an agent could not do it either.
    pub mistake: bool,
    /// How to say it then, with a time or a name to put in place.
    pub like: Option<String>,
    /// Requests close to it that work, by what they do.
    pub say: Vec<Vec<Step>>,
    /// Where it is picked by hand.
    pub open: Option<Open>,
    pub actions: Vec<&'static Action>,
}

impl Near {
    fn to(words: &str, scene: &Scene) -> Self {
        let near = actions::closest(words, scene, 3);
        let steps = |say: &String| {
            let steps = actions::understand(say, scene);
            steps.iter().map(Step::from).collect()
        };
        Self {
            why: near.why,
            mistake: near.mistake,
            like: near.like.filter(|_| near.mistake),
            say: near.say.iter().map(steps).collect(),
            open: near.open,
            actions: near.actions,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.why.is_none() && self.say.is_empty() && self.open.is_none() && self.actions.is_empty()
    }
}

pub(in crate::app) struct Mind {
    questions: mpsc::Sender<Question>,
    answers: mpsc::Receiver<Answer>,
    asked: Option<About>,
    pub answer: Answer,
    /// A copy of the edit for the thread, and which edit it is.
    project: Option<((u64, u64), Arc<Project>)>,
    measuring: Option<Measuring>,
    /// The recordings that were measured, by project and number of files.
    heard: Option<(u64, usize)>,
    /// Actions a person asked not to be offered again.
    hidden: Vec<String>,
}

struct Measuring {
    done: mpsc::Receiver<()>,
    stop: Stop,
}

impl Drop for Measuring {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl Default for Mind {
    fn default() -> Self {
        let (questions, waiting) = mpsc::channel::<Question>();
        let (reply, answers) = mpsc::channel();
        thread::spawn(move || {
            let mut last: Option<(About, Vec<Suggestion>)> = None;
            while let Ok(mut question) = waiting.recv() {
                // Only the newest matters to somebody who goes on typing.
                while let Ok(newer) = waiting.try_recv() {
                    question = newer;
                }
                let scene = Scene {
                    ws: &question.ws,
                    project: &question.project,
                    file: &question.file,
                    at: question.about.at,
                    selection: &question.about.selection,
                };
                let place = About {
                    words: String::new(),
                    ..question.about.clone()
                };
                let suggestions = match &last {
                    Some((old, suggestions)) if *old == place => suggestions.clone(),
                    _ => actions::suggest(&scene, SUGGESTIONS),
                };
                last = Some((place, suggestions.clone()));
                let words = question.about.words.trim();
                let mut answer = Answer {
                    suggestions,
                    ..Default::default()
                };
                if !words.is_empty() {
                    answer.paid = actions::paid(words, &scene);
                    let free = answer.paid.is_none();
                    if free {
                        answer.matches = actions::understand(words, &scene);
                    }
                    if free
                        && answer.matches.is_empty()
                        && let Some((before, order)) = orders::tail(words)
                    {
                        answer.matches = actions::understand(before, &scene);
                        answer.then = Some(order).filter(|_| !answer.matches.is_empty());
                    }
                    answer.places = actions::places(&answer.matches, &scene);
                    if free && answer.matches.is_empty() {
                        answer.part = part(words, &scene);
                    }
                    // One word is the start of something.
                    let several = words.split_whitespace().count() > 1;
                    let known = !answer.matches.is_empty() || answer.paid.is_some();
                    if several && !known && answer.part.is_empty() {
                        answer.near = Near::to(words, &scene);
                    }
                }
                answer.about = question.about;
                if reply.send(answer).is_err() {
                    break;
                }
                crate::wake();
            }
        });
        let hidden = veecut_engine::config::Config::load();
        Self {
            questions,
            answers,
            asked: None,
            answer: Answer::default(),
            project: None,
            measuring: None,
            heard: None,
            hidden: hidden.map_or_else(|_| Vec::new(), |config| config.studio.not_suggested),
        }
    }
}

/// The parts of a request that stand on their own, when all of it is too much: "cut the pauses and
/// make it funnier". A "but" changes what comes before it, so nothing is taken from such a one.
fn part(words: &str, scene: &Scene) -> Vec<Match> {
    let lower = words.to_lowercase();
    let changed = ["but", "except", "pero", "maliban", "unless", "without"];
    if lower.split_whitespace().any(|word| changed.contains(&word)) {
        return Vec::new();
    }
    let joins = ["and", "then", "tapos", "at", "saka", "also", "plus"];
    let mut parts = vec![Vec::new()];
    for word in words.split_whitespace() {
        if joins.contains(&word.to_lowercase().as_str()) {
            parts.push(Vec::new());
            continue;
        }
        let ends = word.ends_with([',', '.', ';']);
        let last = parts.last_mut().expect("one to begin with");
        last.push(word.trim_end_matches([',', '.', ';']));
        if ends {
            parts.push(Vec::new());
        }
    }
    if parts.len() < 2 {
        return Vec::new();
    }
    let understood = parts.iter().filter(|part| !part.is_empty());
    understood
        .flat_map(|part| actions::understand(&part.join(" "), scene))
        .collect()
}

impl Mind {
    /// Asks about the edit as it is, and about `words`, unless that is what it was asked last.
    pub fn think(
        &mut self,
        ws: &Workspace,
        doc: &Document,
        epoch: u64,
        at: f64,
        selection: Vec<String>,
        words: String,
    ) {
        while let Ok(answer) = self.answers.try_recv() {
            self.answer = answer;
        }
        let mut measured = self.asked.as_ref().map_or(0, |about| about.measured);
        if self
            .measuring
            .as_ref()
            .is_some_and(|m| !matches!(m.done.try_recv(), Err(mpsc::TryRecvError::Empty)))
        {
            self.measuring = None;
            measured += 1;
        }
        let edit = (epoch, doc.revision);
        let about = About {
            edit,
            measured,
            at,
            selection,
            words,
        };
        if self.asked.as_ref() == Some(&about) {
            return;
        }
        let project = match &self.project {
            Some((known, project)) if *known == edit => Arc::clone(project),
            _ => Arc::new(doc.project.clone()),
        };
        self.project = Some((edit, Arc::clone(&project)));
        let files = (epoch, project.assets.len());
        if self.heard != Some(files) && project.duration() > 0.0 {
            self.heard = Some(files);
            self.measure(ws.clone(), doc.path.clone(), Arc::clone(&project));
        }
        self.asked = Some(about.clone());
        let _ = self.questions.send(Question {
            about,
            ws: ws.clone(),
            file: doc.path.clone(),
            project,
        });
    }

    /// Reads how loud the recordings are, so that the pauses are counted and not guessed.
    fn measure(&mut self, ws: Workspace, file: PathBuf, project: Arc<Project>) {
        let (tx, done) = mpsc::channel();
        let stop = Stop::default();
        let stopped = stop.clone();
        thread::spawn(move || {
            let scene = Scene {
                ws: &ws,
                project: &project,
                file: &file,
                at: 0.0,
                selection: &[],
            };
            // A missing file is named by its own message.
            let _ = actions::measure(&scene, &stopped);
            let _ = tx.send(());
            crate::wake();
        });
        self.measuring = Some(Measuring { done, stop });
    }

    /// The answer to what was asked last is in.
    pub fn settled(&self) -> bool {
        self.asked.as_ref() == Some(&self.answer.about)
    }

    /// Settled, with the pauses counted: what a picture for the documentation waits for.
    pub fn ready(&self) -> bool {
        self.settled() && self.measuring.is_none()
    }

    /// The next steps, those that go on with what was just done first.
    pub fn suggestions(&self, last: Option<Group>) -> Vec<&Suggestion> {
        let offered = |s: &&Suggestion| !self.hidden.iter().any(|id| id == s.action);
        let mut all: Vec<_> = self.answer.suggestions.iter().filter(offered).collect();
        if last.is_some() {
            all.sort_by_key(|s| actions::find(s.action).map(|a| a.group) != last);
        }
        all
    }

    pub fn hide(&mut self, action: &str) {
        self.hidden.push(action.into());
    }
}

/// The words with "clip 1" as the engine says it: "this" for what is pointed at, "here" for a
/// moment. None when they point at several things, which only an agent can keep apart.
pub(in crate::app) fn plain_words(
    words: &str,
    things: &[Thing],
    project: &Project,
) -> Option<String> {
    let [thing] = things else {
        return things.is_empty().then(|| words.to_owned());
    };
    let stands_for = match thing.what {
        What::Moment(_) => "here",
        _ => "this",
    };
    Some(words.replace(&thing.word(project), stands_for))
}

/// `matches` with the spot or the stretch that was marked filled in. None when none of them can
/// take it, so that nothing a person pointed at is dropped without a word.
pub(in crate::app) fn fit(matches: &[Match], things: &[Thing]) -> Option<Vec<Step>> {
    let mut steps: Vec<Step> = matches.iter().map(Step::from).collect();
    let thing = match things {
        [] => return (!steps.is_empty()).then_some(steps),
        [thing] => thing,
        _ => return None,
    };
    let step = steps.iter_mut().find(|step| takes(step, &thing.what))?;
    let values = match thing.what {
        What::Item(_) | What::Moment(_) => vec![],
        What::Area { region: r, .. } => vec![
            ("x", f64::from(r.x)),
            ("y", f64::from(r.y)),
            ("w", f64::from(r.w)),
            ("h", f64::from(r.h)),
        ],
        What::Part { from, to } => vec![("from", from), ("to", to)],
    };
    for (id, value) in values {
        step.inputs.insert(id.into(), format!("{value:.4}"));
    }
    Some(steps)
}

/// Whether any of `steps` is done to the selected clip only. The others are for the whole video.
pub(in crate::app) fn local(steps: &[Step]) -> bool {
    let part = What::Part { from: 0.0, to: 0.0 };
    steps.iter().any(|step| takes(step, &part))
}

/// Whether `step` can be done to `what`, and was not told another place.
fn takes(step: &Step, what: &What) -> bool {
    let free = |id: &str| {
        let inputs = actions::find(&step.action).map_or(&[][..], |a| a.inputs);
        let moment = |kind: &InputKind| matches!(kind, InputKind::Seconds { default: None, .. });
        inputs.iter().any(|i| i.id == id && moment(&i.kind)) && !step.inputs.contains_key(id)
    };
    match what {
        What::Item(_) | What::Moment(_) => true,
        What::Area { .. } => step.action == "hide_this" && !step.inputs.contains_key("area"),
        What::Part { .. } => free("from") && free("to"),
    }
}
