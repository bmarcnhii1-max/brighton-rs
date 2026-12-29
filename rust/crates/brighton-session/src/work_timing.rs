//! Emulation thread work accounting, ported from
//! `engine/session/BrightonWorkTiming.swift`.

/// Host time spent working, pacing the iOS clock and awaiting device events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrightonWorkTiming {
    busy_nanoseconds: u64,
    pacing_nanoseconds: u64,
    awaiting_nanoseconds: u64,
    forgiven_lags: u64,
    forgiven_lag_nanoseconds: u64,
    pending_work: u64,
    last_report: u64,
}

impl BrightonWorkTiming {
    pub fn new(now: u64) -> Self {
        Self {
            busy_nanoseconds: 0,
            pacing_nanoseconds: 0,
            awaiting_nanoseconds: 0,
            forgiven_lags: 0,
            forgiven_lag_nanoseconds: 0,
            pending_work: 0,
            last_report: now,
        }
    }

    pub fn busy_nanoseconds(&self) -> u64 {
        self.busy_nanoseconds
    }

    pub fn pacing_nanoseconds(&self) -> u64 {
        self.pacing_nanoseconds
    }

    pub fn awaiting_nanoseconds(&self) -> u64 {
        self.awaiting_nanoseconds
    }

    pub fn forgiven_lags(&self) -> u64 {
        self.forgiven_lags
    }

    pub fn forgiven_lag_nanoseconds(&self) -> u64 {
        self.forgiven_lag_nanoseconds
    }

    pub fn idle_nanoseconds(&self) -> u64 {
        self.pacing_nanoseconds
            .wrapping_add(self.awaiting_nanoseconds)
    }

    pub fn waited(&mut self, nanoseconds: u64, pacing: bool) {
        if pacing {
            self.pacing_nanoseconds = self.pacing_nanoseconds.wrapping_add(nanoseconds);
        } else {
            self.awaiting_nanoseconds = self.awaiting_nanoseconds.wrapping_add(nanoseconds);
        }
    }

    /// The host fell more than the bound behind the iOS clock and the clock
    /// was pinned to real time again.
    pub fn forgave(&mut self, lag_nanoseconds: u64) {
        self.forgiven_lags = self.forgiven_lags.wrapping_add(1);
        self.forgiven_lag_nanoseconds = self
            .forgiven_lag_nanoseconds
            .wrapping_add(lag_nanoseconds);
    }

    /// A report contains only work, even when a cycle also slept to pace the
    /// iOS clock.
    pub fn finish(
        &mut self,
        elapsed: u64,
        waited: u64,
        now: u64,
        target: u64,
        suspended: bool,
    ) -> Option<u64> {
        let busy = elapsed.wrapping_sub(elapsed.min(waited));
        self.busy_nanoseconds = self.busy_nanoseconds.wrapping_add(busy);
        self.pending_work = self.pending_work.wrapping_add(busy);
        if suspended {
            self.pending_work = 0;
            self.last_report = now;
            return None;
        }
        if target == 0 || now.wrapping_sub(self.last_report) < target {
            return None;
        }
        let actual = self.pending_work;
        self.pending_work = 0;
        self.last_report = now;
        if actual == 0 {
            None
        } else {
            Some(actual)
        }
    }
}
