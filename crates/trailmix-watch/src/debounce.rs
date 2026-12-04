use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Collapses bursts of "this folder changed" into one report per folder.
///
/// A folder is reported once `quiet` has passed since its last event, or `max_wait` since its
/// first unreported one, whichever comes first, so a folder that is constantly written to is
/// still refreshed now and then instead of never. Time is passed in, so it is testable.
pub struct Debouncer {
    quiet: Duration,
    max_wait: Duration,
    /// folder -> (first unreported event, latest event)
    pending: HashMap<PathBuf, (Instant, Instant)>,
}

impl Debouncer {
    pub fn new(quiet: Duration, max_wait: Duration) -> Debouncer {
        Debouncer {
            quiet,
            max_wait,
            pending: HashMap::new(),
        }
    }

    pub fn push(&mut self, dir: PathBuf, now: Instant) {
        self.pending
            .entry(dir)
            .and_modify(|(_, last)| *last = now)
            .or_insert((now, now));
    }

    fn deadline_of(&self, first: Instant, last: Instant) -> Instant {
        (last + self.quiet).min(first + self.max_wait)
    }

    /// When the next folder becomes due, if any are pending.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.pending
            .values()
            .map(|&(f, l)| self.deadline_of(f, l))
            .min()
    }

    /// Takes the folders that are due at `now`.
    pub fn due(&mut self, now: Instant) -> Vec<PathBuf> {
        let ready: Vec<PathBuf> = self
            .pending
            .iter()
            .filter(|(_, (f, l))| self.deadline_of(*f, *l) <= now)
            .map(|(d, _)| d.clone())
            .collect();
        for d in &ready {
            self.pending.remove(d);
        }
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_burst_becomes_one_report_after_things_go_quiet() {
        let t0 = Instant::now();
        let mut d = Debouncer::new(ms(150), ms(1000));
        for i in 0..50 {
            d.push("/a".into(), t0 + ms(i * 2));
        }
        assert!(
            d.due(t0 + ms(200)).is_empty(),
            "still inside the quiet window of the last event"
        );
        assert_eq!(d.due(t0 + ms(98 + 150)), vec![PathBuf::from("/a")]);
        assert!(d.due(t0 + ms(5000)).is_empty(), "reported once");
        assert_eq!(d.next_deadline(), None);
    }

    #[test]
    fn a_folder_that_never_goes_quiet_is_still_reported() {
        let t0 = Instant::now();
        let mut d = Debouncer::new(ms(150), ms(1000));
        for i in 0..40 {
            d.push("/busy".into(), t0 + ms(i * 50)); // an event every 50 ms for 2 s
        }
        assert_eq!(d.due(t0 + ms(1000)), vec![PathBuf::from("/busy")]);
    }

    #[test]
    fn folders_are_independent() {
        let t0 = Instant::now();
        let mut d = Debouncer::new(ms(100), ms(1000));
        d.push("/a".into(), t0);
        d.push("/b".into(), t0 + ms(80));
        assert_eq!(d.due(t0 + ms(100)), vec![PathBuf::from("/a")]);
        assert_eq!(d.next_deadline(), Some(t0 + ms(180)));
        assert_eq!(d.due(t0 + ms(180)), vec![PathBuf::from("/b")]);
    }
}
