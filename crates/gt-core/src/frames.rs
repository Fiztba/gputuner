//! Frame times of a program, from the moments at which it presented
//! ("Milestone 5: the overlay" in `docs/ARCHITECTURE.md`). Pure.
//!
//! [`PresentLog`] is the service's side: it sorts the presents of one
//! program into series and hands out the frame times of the one that is the
//! game's picture. [`FrameTimes`] is the client's side: the frame rate, the
//! 1 % low and the line the overlay draws. [`summary`] is for a whole run.

use std::collections::VecDeque;

/// Who reported a present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PresentFrom {
    /// Windows' graphics interface inside the program (Direct3D 10 and
    /// later): once for each call of the program's.
    Dxgi,
    /// Windows' graphics kernel: whatever interface the program uses.
    Kernel,
}

/// One present of a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Present {
    /// The program that presented.
    pub pid: u32,
    /// Who reported it.
    pub from: PresentFrom,
    /// Which picture of the program's it belongs to: a swap chain or a
    /// window. Only ever compared.
    pub picture: u64,
    /// When, in units of 100 nanoseconds from any fixed moment.
    pub at: u64,
}

/// 100-nanosecond units in a second.
const SECOND: u64 = 10_000_000;
/// How long a present is kept for a client that has not asked for it yet.
const KEPT: u64 = 5 * SECOND;
/// The most presents kept of one series.
const KEPT_COUNT: usize = 8_192;
/// The most series of one program: a program that keeps making swap chains
/// must not grow the service.
const SERIES: usize = 8;

#[derive(Debug)]
struct Series {
    /// Never given twice in one log.
    id: u32,
    from: PresentFrom,
    picture: u64,
    /// The number of the first entry of `at`.
    first: u64,
    at: VecDeque<u64>,
}

impl Series {
    fn next(&self) -> u64 {
        self.first + self.at.len() as u64
    }

    fn newest(&self) -> u64 {
        self.at.back().copied().unwrap_or(0)
    }

    /// The presents of the second before `now`.
    fn in_last_second(&self, now: u64) -> usize {
        self.at.iter().rev().take_while(|at| now.saturating_sub(**at) < SECOND).count()
    }
}

/// What a client gets for one question.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewFrames {
    /// Which series the times are of; 0 while the program has presented
    /// nothing. When it changes, the client begins afresh.
    pub series: u32,
    /// What to ask from the next time.
    pub next: u64,
    /// The frame times since then, oldest first, in microseconds.
    pub frames_us: Vec<u32>,
}

/// The newest presents of one program, by series.
#[derive(Debug, Default)]
pub struct PresentLog {
    series: Vec<Series>,
    chosen: u32,
    ids: u32,
}

impl PresentLog {
    /// Takes one present.
    pub fn add(&mut self, from: PresentFrom, picture: u64, at: u64) {
        let found = self.series.iter().position(|s| s.from == from && s.picture == picture);
        let index = found.unwrap_or_else(|| {
            if self.series.len() == SERIES {
                // The one that has been silent longest makes room.
                let oldest = (0..SERIES).min_by_key(|i| self.series[*i].newest()).unwrap_or(0);
                self.series.swap_remove(oldest);
            }
            self.ids += 1;
            self.series.push(Series { id: self.ids, from, picture, first: 0, at: VecDeque::new() });
            self.series.len() - 1
        });
        let series = &mut self.series[index];
        // Never backwards: a frame time is a length.
        let at = at.max(series.newest());
        series.at.push_back(at);
        while series.at.len() > KEPT_COUNT || series.at.front().is_some_and(|old| at - old > KEPT) {
            series.at.pop_front();
            series.first += 1;
        }
    }

    /// The series that is the game's picture, by how often each presented
    /// in the last second: the busiest one, and of the two reporters the
    /// program's own calls, unless the kernel saw clearly more pictures
    /// (frames the driver made in between). The one chosen before stays
    /// while it is not clearly behind, so that two pictures of about the
    /// same rate do not take turns.
    fn choose(&mut self) {
        let now = self.series.iter().map(Series::newest).max().unwrap_or(0);
        let best = |from: PresentFrom| {
            let of = || self.series.iter().filter(|s| s.from == from).map(|s| (s.id, s.in_last_second(now)));
            let most = of().max_by_key(|(_, count)| *count).filter(|(_, count)| *count > 0)?;
            Some(of().find(|(id, count)| *id == self.chosen && count * 2 >= most.1).unwrap_or(most))
        };
        self.chosen = match (best(PresentFrom::Dxgi), best(PresentFrom::Kernel)) {
            (Some(own), Some(kernel)) if own.1 * 5 >= kernel.1 * 4 => own.0,
            (_, Some(kernel)) => kernel.0,
            (Some(own), None) => own.0,
            (None, None) => return,
        };
    }

    /// The frame times since `after` of `series`, as an earlier answer gave
    /// the two; everything kept when they are not of the series now chosen.
    pub fn since(&mut self, series: u32, after: u64) -> NewFrames {
        self.choose();
        let Some(chosen) = self.series.iter().find(|s| s.id == self.chosen) else {
            return NewFrames::default();
        };
        // The first present kept has none before it to measure from.
        let oldest = chosen.first + 1;
        let from = if series == chosen.id { after.max(oldest) } else { oldest };
        let skip = usize::try_from(from - oldest).unwrap_or(usize::MAX);
        let times = chosen.at.iter().zip(chosen.at.iter().skip(1)).skip(skip);
        let frames_us = times.map(|(a, b)| u32::try_from((b - a) / 10).unwrap_or(u32::MAX)).collect();
        NewFrames { series: chosen.id, next: chosen.next().max(from), frames_us }
    }

    /// How often each reporter saw this program present in the last second,
    /// for a probe: the busiest series of each.
    pub fn rates(&self) -> (usize, usize) {
        let now = self.series.iter().map(Series::newest).max().unwrap_or(0);
        let most = |from| {
            let of = self.series.iter().filter(|s| s.from == from);
            of.map(|s| s.in_last_second(now)).max().unwrap_or(0)
        };
        (most(PresentFrom::Dxgi), most(PresentFrom::Kernel))
    }
}

/// Microseconds in a second.
const SECOND_US: u64 = 1_000_000;
/// The 1 % low is taken over this long.
const LOW_OVER_US: u64 = 30 * SECOND_US;
/// Fewer frames than this say nothing about one in a hundred.
const LOW_NEEDS: usize = 100;

/// The rate at which frames of `us` microseconds come.
fn rate(us: f64) -> f64 {
    SECOND_US as f64 / us
}

/// The frame time that 99 of 100 frames do not exceed. `times` is sorted.
fn percentile_99(times: &[u32]) -> u32 {
    let rank = (times.len() * 99).div_ceil(100);
    times[rank.saturating_sub(1)]
}

/// The newest frame times of one game, as a client keeps them.
#[derive(Debug, Default)]
pub struct FrameTimes {
    times: VecDeque<u32>,
    /// The sum of `times`.
    held_us: u64,
    /// The sum of every time ever added: where the line's columns begin
    /// and end, so that they do not flicker as it moves.
    total_us: u64,
}

impl FrameTimes {
    /// Forgets everything, for another game or another series.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes the frame times of one answer, oldest first.
    pub fn add(&mut self, frames_us: &[u32]) {
        for us in frames_us {
            self.times.push_back(*us);
            self.held_us += u64::from(*us);
            self.total_us += u64::from(*us);
        }
        while self.times.len() > 1 && self.held_us - u64::from(self.times[0]) >= LOW_OVER_US {
            let gone = self.times.pop_front().unwrap_or(0);
            self.held_us -= u64::from(gone);
        }
    }

    /// Whether there is a frame.
    pub fn is_empty(&self) -> bool {
        self.times.is_empty()
    }

    /// The mean frame time of the last second, in microseconds.
    pub fn mean_us(&self) -> Option<f64> {
        let (mut sum, mut count) = (0u64, 0u32);
        for us in self.times.iter().rev() {
            sum += u64::from(*us);
            count += 1;
            if sum >= SECOND_US {
                break;
            }
        }
        (sum > 0).then(|| sum as f64 / f64::from(count))
    }

    /// The frame rate of the last second.
    pub fn fps(&self) -> Option<f64> {
        self.mean_us().map(rate)
    }

    /// The 1 % low: the rate that belongs to the 99th percentile of the
    /// frame times of the last 30 seconds.
    pub fn low_fps(&self) -> Option<f64> {
        if self.times.len() < LOW_NEEDS {
            return None;
        }
        let mut times: Vec<u32> = self.times.iter().copied().collect();
        times.sort_unstable();
        Some(percentile_99(&times)).filter(|us| *us > 0).map(|us| rate(f64::from(us)))
    }

    /// The newest `columns` stretches of `column_us` each, oldest first,
    /// each with its longest frame; `None` where nothing is known. A frame
    /// longer than a stretch fills every one it covers.
    pub fn line(&self, columns: usize, column_us: u64) -> Vec<Option<u32>> {
        let mut line = vec![None; columns];
        if columns == 0 || column_us == 0 || self.times.is_empty() {
            return line;
        }
        let last = self.total_us.saturating_sub(1) / column_us;
        let mut end = self.total_us;
        for us in self.times.iter().rev() {
            let begin = end - u64::from(*us);
            let (from, to) = (begin / column_us, end.saturating_sub(1).max(begin) / column_us);
            if last.saturating_sub(to) >= columns as u64 {
                break;
            }
            for column in from..=to.min(last) {
                let back = usize::try_from(last - column).unwrap_or(usize::MAX);
                if back < columns {
                    let cell: &mut Option<u32> = &mut line[columns - 1 - back];
                    *cell = Some(cell.map_or(*us, |held| held.max(*us)));
                }
            }
            end = begin;
        }
        line
    }
}

/// A whole run in four numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSummary {
    /// How many frames.
    pub frames: usize,
    /// How long they took together, in microseconds.
    pub length_us: u64,
    /// Frames over their length.
    pub average_fps: f64,
    /// As [`FrameTimes::low_fps`], over the whole run.
    pub low_fps: Option<f64>,
    /// The longest frame, in microseconds.
    pub slowest_us: u32,
}

/// Sums up a run; `None` without a frame.
pub fn summary(frames_us: &[u32]) -> Option<FrameSummary> {
    let length_us: u64 = frames_us.iter().copied().map(u64::from).sum();
    if length_us == 0 {
        return None;
    }
    let mut times = frames_us.to_vec();
    times.sort_unstable();
    let low = (times.len() >= LOW_NEEDS).then(|| percentile_99(&times)).filter(|us| *us > 0);
    Some(FrameSummary {
        frames: times.len(),
        length_us,
        average_fps: rate(length_us as f64 / times.len() as f64),
        low_fps: low.map(|us| rate(f64::from(us))),
        slowest_us: times.last().copied().unwrap_or(0),
    })
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;
