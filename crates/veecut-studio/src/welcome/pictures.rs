//! Pictures Higgsfield can make for the lines that have none. They are paid for, so a first cut
//! asks for them only after its price was shown for exactly what is in the box, and stops when the
//! real price is higher.

use std::hash::{DefaultHasher, Hash, Hasher};

use anyhow::ensure;
use veecut_engine::config;

use super::*;

/// Whether to make them, and the free price check that comes first.
#[derive(Default)]
pub(super) struct Pictures {
    pub on: bool,
    /// Tells what the price below was for.
    inputs: u64,
    job: Option<(u64, Job<Check>)>,
    result: Option<Result<Check, String>>,
}

struct Check {
    readiness: generate::Readiness,
    estimate: Option<Result<Estimate, String>>,
}

/// What stands between a person and the pictures.
pub(super) enum Price<'a> {
    Checking,
    /// Higgsfield has to be connected or signed in first.
    Connect,
    Known(&'a Estimate),
    Problem(&'a str),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Estimate {
    pub count: usize,
    pub credits: f64,
    pub cap: f64,
}

impl Estimate {
    fn new(
        count: usize,
        unit: f64,
        balance: f64,
        remaining: f64,
        limits: &generate::Limits,
    ) -> Result<Self> {
        ensure!(
            [unit, balance, remaining, limits.per_job, limits.per_day]
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "Higgsfield gave no price that VeeCut can read."
        );
        ensure!(
            unit <= limits.per_job,
            "One picture costs {unit:.2} credits, above your limit of {:.2} for one.",
            limits.per_job
        );
        let credits = count as f64 * unit;
        ensure!(credits.is_finite(), "The price is too large.");
        ensure!(
            credits <= remaining && credits <= balance,
            "{count} pictures cost {credits:.2} credits. You have {balance:.2}, \
             and {remaining:.2} left for today."
        );
        Ok(Self {
            count,
            credits,
            cap: (credits * 1.5).min(remaining).min(balance),
        })
    }

    /// "6 pictures, 4.50 credits"
    pub fn words(&self) -> String {
        let noun = if self.count == 1 {
            "picture"
        } else {
            "pictures"
        };
        format!(
            "About {} {noun}, {:.2} credits. Never more than {:.2}.",
            self.count, self.credits, self.cap
        )
    }
}

impl Check {
    fn run(canvas: &Canvas, count: usize) -> Self {
        let hf = generate::Higgsfield::find();
        let readiness = hf
            .as_ref()
            .map_or(generate::Readiness::NotInstalled, |hf| hf.status());
        let estimate = match (&hf, &readiness) {
            (Some(hf), generate::Readiness::Ready { credits, .. }) => {
                let estimate = || -> Result<Estimate> {
                    let limits = Config::load()?.higgsfield_limits();
                    let spent = generate::spent_today(&config::home());
                    let remaining = (limits.per_day - spent).max(0.0);
                    let unit = generate::picture_estimate(hf, canvas)?;
                    Estimate::new(count, unit, *credits, remaining, &limits)
                };
                Some(estimate().map_err(|error| format!("{error:#}")))
            }
            _ => None,
        };
        Self {
            readiness,
            estimate,
        }
    }
}

impl Pictures {
    /// Compares what is in the box with what the price was for. A change takes the price and the
    /// person's yes away: it was for something else.
    pub fn follow(&mut self, inputs: impl Hash) {
        let mut hasher = DefaultHasher::new();
        inputs.hash(&mut hasher);
        let inputs = hasher.finish();
        if self.inputs != inputs {
            self.inputs = inputs;
            self.again();
        }
    }

    /// Asks for the price again.
    pub fn again(&mut self) {
        self.on = false;
        self.result = None;
    }

    /// Takes in a price, unless it is for what was in the box before.
    fn poll(&mut self) {
        if let Some((inputs, job)) = &mut self.job
            && let Some(result) = job.finished()
        {
            if *inputs == self.inputs {
                self.result = Some(result);
            }
            self.job = None;
        }
    }

    /// Asks Higgsfield what `count` pictures cost, once for the same inputs.
    pub fn price(&mut self, canvas: &Canvas, count: usize) -> Price<'_> {
        self.poll();
        if self.job.is_none() && self.result.is_none() {
            let canvas = canvas.clone();
            let job = Job::spawn(move |_| Ok(Check::run(&canvas, count)));
            self.job = Some((self.inputs, job));
        }
        match &self.result {
            None => Price::Checking,
            Some(Err(error)) => Price::Problem(error),
            Some(Ok(check)) => match (&check.readiness, &check.estimate) {
                (generate::Readiness::Ready { .. }, Some(Ok(estimate))) => Price::Known(estimate),
                (generate::Readiness::Ready { .. }, Some(Err(error))) => Price::Problem(error),
                (generate::Readiness::CheckFailed(error), _) => Price::Problem(error),
                _ => Price::Connect,
            },
        }
    }

    /// The price somebody said yes to.
    pub fn accepted(&self) -> Option<&Estimate> {
        let check = self.result.as_ref()?.as_ref().ok()?;
        let estimate = check.estimate.as_ref()?.as_ref().ok()?;
        (self.on && estimate.count > 0).then_some(estimate)
    }
}

pub(super) fn suits(kind: VideoKind) -> bool {
    matches!(
        kind,
        VideoKind::Explainer | VideoKind::Promo | VideoKind::MusicVideo | VideoKind::Documentary
    )
}

/// How many pictures a first cut would ask for: one for each line it shows, or one for every four
/// seconds that are spoken or sung, less the ones that were given. The recipe asks for the real
/// price of the real lines later, and it has to fit under the cap.
pub(super) fn missing(kind: VideoKind, lines: usize, seconds: f64, given: usize) -> usize {
    let beat = matches!(kind, VideoKind::Promo | VideoKind::MusicVideo);
    if !suits(kind) || beat && given > 0 {
        return 0;
    }
    let count = if beat && lines > 0 {
        lines
    } else if seconds.is_finite() && seconds > 0.0 {
        (seconds / 4.0).ceil() as usize
    } else {
        0
    };
    count.saturating_sub(given)
}

/// Lets a run pay `quote` when it fits what was accepted and what is left.
pub(super) fn approve(cap: Option<f64>, quote: &generate::PictureQuote) -> Result<f64> {
    let cap = cap.context("Nobody agreed to pay for pictures.")?;
    ensure!(
        [cap, quote.credits, quote.balance, quote.remaining_today]
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0),
        "Higgsfield gave no price that VeeCut can read. No pictures were made."
    );
    ensure!(
        quote.credits <= cap,
        "{} pictures cost {:.2} credits, more than the {:.2} you agreed to. No pictures were made.",
        quote.count,
        quote.credits,
        cap
    );
    ensure!(
        quote.credits <= quote.balance && quote.credits <= quote.remaining_today,
        "The pictures cost {:.2} credits. You have {:.2}, and {:.2} left for today. \
         No pictures were made.",
        quote.credits,
        quote.balance,
        quote.remaining_today
    );
    Ok(quote.credits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_counted_by_line_or_by_time_less_the_ones_given() {
        let count = missing;
        assert_eq!(count(VideoKind::Promo, 3, 60.0, 0), 3);
        assert_eq!(count(VideoKind::MusicVideo, 0, 40.0, 0), 10);
        // Footage under a song is enough for all of it.
        assert_eq!(count(VideoKind::MusicVideo, 2, 40.0, 1), 0);
        assert_eq!(count(VideoKind::Explainer, 9, 22.0, 2), 4);
        assert_eq!(count(VideoKind::Explainer, 0, 4.0, 10), 0);
        assert_eq!(count(VideoKind::Vlog, 1, 22.0, 0), 0);
        for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(count(VideoKind::Explainer, 0, seconds, 0), 0);
        }
    }

    #[test]
    fn an_estimate_caps_the_total_and_keeps_the_count() {
        let limits = generate::Limits {
            per_job: 2.0,
            per_day: 20.0,
        };
        let cap = |unit, balance, remaining| {
            Estimate::new(6, unit, balance, remaining, &limits)
                .ok()
                .map(|estimate| {
                    assert_eq!((estimate.count, estimate.credits), (6, 6.0 * unit));
                    estimate.cap
                })
        };
        assert_eq!(cap(0.75, 100.0, 20.0), Some(6.75));
        assert_eq!(cap(0.75, 100.0, 6.0), Some(6.0));
        assert_eq!(cap(0.75, 5.0, 20.0), Some(5.0));
        assert_eq!(cap(2.01, 100.0, 20.0), None);
        assert_eq!(cap(0.75, 4.0, 20.0), None);
        assert_eq!(cap(0.75, 100.0, 4.0), None);
        for price in [-1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(cap(price, 100.0, 20.0), None);
        }
    }

    fn known() -> Check {
        Check {
            readiness: generate::Readiness::Ready {
                plan: "test".into(),
                credits: 100.0,
            },
            estimate: Some(Ok(Estimate {
                count: 6,
                credits: 4.5,
                cap: 6.75,
            })),
        }
    }

    #[test]
    fn a_change_in_the_box_takes_the_yes_away_and_a_late_price_cannot_bring_it_back() {
        let mut pictures = Pictures::default();
        pictures.follow(("script", 1));
        pictures.result = Some(Ok(known()));
        pictures.on = true;
        pictures.follow(("script", 1));
        assert_eq!(pictures.accepted().map(|estimate| estimate.cap), Some(6.75));
        pictures.follow(("another script", 1));
        assert!(pictures.accepted().is_none() && !pictures.on);

        pictures.job = Some((pictures.inputs, Job::spawn(|_| Ok(known()))));
        pictures.follow(("script", 2));
        let began = Instant::now();
        while pictures.job.is_some() {
            assert!(began.elapsed() < Duration::from_secs(5));
            pictures.poll();
        }
        assert!(pictures.result.is_none());
    }

    #[test]
    fn the_real_price_must_fit_what_was_accepted_and_what_is_left() {
        let mut quote = generate::PictureQuote {
            count: 9,
            credits: 6.75,
            balance: 100.0,
            remaining_today: 20.0,
        };
        assert_eq!(approve(Some(6.75), &quote).unwrap(), 6.75);
        quote.credits = 6.750_001;
        assert!(approve(Some(6.75), &quote).is_err());
        quote.credits = 6.0;
        quote.balance = 5.0;
        assert!(approve(Some(6.75), &quote).is_err());
        quote.balance = 100.0;
        quote.remaining_today = 5.0;
        assert!(approve(Some(6.75), &quote).is_err());
        quote.remaining_today = 20.0;
        assert!(approve(None, &quote).is_err());
        assert!(approve(Some(f64::NAN), &quote).is_err());
        quote.credits = f64::NAN;
        assert!(approve(Some(6.75), &quote).is_err());
    }
}
