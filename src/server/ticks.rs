//! How many ticks a second a running server manages (20 is full speed), and when that has been too
//! low for too long.
//!
//! BDS has no command for this without cheats. It does take one console command each time around
//! its main loop, so asking again as soon as the answer comes times every loop. Measured on
//! 1.26.70.3 against a script that counted the ticks: a loop runs the ticks that are due, but never
//! more than two. A healthy loop takes 35 to 100 ms and loses nothing; in a longer one, all the time
//! past two ticks is lost.

use std::hint::black_box;
use std::time::{Duration, Instant};

/// A command BDS does not know: it changes nothing and answers with one line.
pub const QUESTION: &str = "oc24tps\n";
const ANSWER: &str = "Unknown command: oc24tps";
/// Rounds in one measurement: over two seconds at full speed.
const ROUNDS: u32 = 40;
/// The time two ticks take at full speed: all that one loop can make up for.
const LOOP_LIMIT: Duration = Duration::from_millis(100);
const FULL_SPEED: f64 = 20.0;
const EVERY: Duration = Duration::from_secs(10);
/// A server that just started is busy loading the world.
const WARM_UP: Duration = Duration::from_secs(60);
/// A measurement that takes longer ends with the rounds it has.
const LIMIT: Duration = Duration::from_secs(15);
/// Below this the server is slow.
pub const SLOW_TPS: f64 = 18.0;
/// How long it must stay slow before anyone is told, and fast before that is forgotten.
const LASTING: Duration = Duration::from_secs(60);

/// Whether the line answers `QUESTION`. Such lines stay out of the log.
pub fn is_answer(line: &str) -> bool {
    line.contains(ANSWER)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ticks {
    pub per_second: f64,
    /// It has been slow for over a minute.
    pub slow: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum News {
    Slow(f64),
    Fine(f64),
}

/// What the caller does next.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    /// Write `QUESTION` to the server.
    pub ask: bool,
    pub news: Option<News>,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Off,
    Resting { until: Instant },
    Measuring { asked: Instant, loops: Option<Loops> },
}

/// The loops timed so far, from the first answer on.
#[derive(Debug, Clone, Copy)]
struct Loops {
    began: Instant,
    last: Instant,
    rounds: u32,
    /// The part of the time that ticks kept up with.
    kept: Duration,
}

impl Loops {
    fn from(began: Instant) -> Loops {
        Loops { began, last: began, rounds: 0, kept: Duration::ZERO }
    }

    fn add(self, now: Instant) -> Loops {
        Loops { last: now, rounds: self.rounds + 1, kept: self.kept + now.duration_since(self.last).min(LOOP_LIMIT), ..self }
    }

    fn per_second(&self) -> f64 {
        FULL_SPEED * self.kept.as_secs_f64() / self.last.duration_since(self.began).as_secs_f64().max(0.001)
    }
}

pub struct TickMeter {
    phase: Phase,
    /// Questions without an answer yet. With two at once a tick would count twice.
    open: u32,
    /// The server has answered before, so silence means it hangs.
    works: bool,
    last: Option<f64>,
    slow_since: Option<Instant>,
    fine_since: Option<Instant>,
    told: bool,
}

impl TickMeter {
    pub fn off() -> TickMeter {
        TickMeter { phase: Phase::Off, open: 0, works: false, last: None, slow_since: None, fine_since: None, told: false }
    }

    /// For a server that just started.
    pub fn started(now: Instant) -> TickMeter {
        TickMeter { phase: Phase::Resting { until: now + WARM_UP }, ..TickMeter::off() }
    }

    pub fn ticks(&self) -> Option<Ticks> {
        self.last.map(|per_second| Ticks { per_second, slow: self.told })
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Off => None,
            Phase::Resting { until } => Some(until),
            Phase::Measuring { asked, .. } => Some(asked + LIMIT),
        }
    }

    /// Drops a measurement that something else would spoil, such as a backup.
    pub fn pause(&mut self, now: Instant) {
        if !matches!(self.phase, Phase::Off) {
            self.phase = Phase::Resting { until: now + EVERY };
        }
    }

    pub fn tick(&mut self, now: Instant) -> Step {
        match self.phase {
            Phase::Resting { until } if now >= until => {
                self.phase = Phase::Measuring { asked: now, loops: None };
                Step { ask: self.may_ask(), news: None }
            }
            Phase::Measuring { asked, .. } if now >= asked + LIMIT && !self.works => {
                // This server answers in another way: no measurement is better than a wrong one.
                self.phase = Phase::Off;
                Step::default()
            }
            Phase::Measuring { asked, loops } if now >= asked + LIMIT => {
                // The loop that has not ended yet counts too: it may be the one that hangs.
                let news = self.measured(loops.unwrap_or(Loops::from(asked)).add(now));
                self.phase = Phase::Measuring { asked: now, loops: None };
                // Ask again even if an answer is still missing: a lost one must not look like a
                // server that hangs for ever.
                self.open = 1;
                Step { ask: true, news }
            }
            _ => Step::default(),
        }
    }

    pub fn answered(&mut self, now: Instant) -> Step {
        self.open = self.open.saturating_sub(1);
        self.works = true;
        let Phase::Measuring { asked, loops } = self.phase else { return Step::default() };
        let loops = loops.map_or(Loops::from(now), |loops| loops.add(now));
        if loops.rounds < ROUNDS {
            self.phase = Phase::Measuring { asked, loops: Some(loops) };
            return Step { ask: self.may_ask(), news: None };
        }
        self.phase = Phase::Resting { until: now + EVERY };
        Step { ask: false, news: self.measured(loops) }
    }

    fn may_ask(&mut self) -> bool {
        let free = self.open == 0;
        if free {
            self.open = 1;
        }
        free
    }

    fn measured(&mut self, loops: Loops) -> Option<News> {
        let (from, now, per_second) = (loops.began, loops.last, loops.per_second());
        self.last = Some(per_second);
        if per_second < SLOW_TPS {
            self.fine_since = None;
            let since = *self.slow_since.get_or_insert(from);
            if !self.told && now.duration_since(since) > LASTING {
                self.told = true;
                return Some(News::Slow(per_second));
            }
        } else {
            self.slow_since = None;
            let since = *self.fine_since.get_or_insert(from);
            if self.told && now.duration_since(since) > LASTING {
                self.told = false;
                return Some(News::Fine(per_second));
            }
        }
        None
    }
}

/// Below this the processor is held back: even a weak one runs well above it when it has work.
const STUCK_GHZ: f64 = 0.5;

/// Whether the processor is stuck at its lowest speed, which some laptops do after the charger
/// loses power for a moment. Windows still names the full speed then, so this times real work.
pub fn processor_is_stuck() -> bool {
    /// Each round is three operations that wait for each other: three clock cycles.
    const LOOPS: u32 = 200_000;
    let mut best = 0.0_f64;
    let end = Instant::now() + Duration::from_millis(100);
    let mut value = black_box(1_u32);
    while Instant::now() < end {
        let start = Instant::now();
        for i in 0..LOOPS {
            value = (value.rotate_left(5) ^ i).wrapping_add(0x9E37_79B9);
        }
        value = black_box(value);
        best = best.max(f64::from(LOOPS) * 3.0 / start.elapsed().as_nanos().max(1) as f64);
    }
    best < STUCK_GHZ
}
