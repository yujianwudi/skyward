//! Coalesce input discovery, never the loss of an already-bound descriptor.
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Refresh(Option<Instant>);

impl Refresh {
    pub fn due(&mut self, now: Instant, notified: bool, removed: bool, missing: bool) -> bool {
        if notified || removed || (missing && self.0.is_none_or(|next| now >= next)) {
            self.0 = Some(now + Duration::from_secs(1));
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_after_a_create_notification_still_rescans() {
        let now = Instant::now();
        let mut refresh = Refresh::default();
        assert!(refresh.due(now, true, false, false));
        // The reused event number was still occupied at the earlier scan.
        assert!(refresh.due(now, false, true, true));
        assert!(!refresh.due(now, false, false, true));
        assert!(refresh.due(now + Duration::from_secs(1), false, false, true));
        assert!(!refresh.due(now + Duration::from_secs(2), false, false, false));
    }
}
