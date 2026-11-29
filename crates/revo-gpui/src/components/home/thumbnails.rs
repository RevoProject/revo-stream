//! When the previews in the scene list are captured again.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How old a preview gets while nothing changes.
const MAX_AGE: Duration = Duration::from_secs(15);
/// Lets a change reach the rendered picture before it is captured.
const SETTLE: Duration = Duration::from_millis(250);
/// Shortest time between two captures, whatever changes.
const MIN_GAP: Duration = Duration::from_millis(800);

#[derive(Debug, Default)]
pub struct ThumbnailQueue {
    /// When each scene is due; unknown scenes are due at once.
    due: HashMap<String, Instant>,
    last: Option<Instant>,
}

impl ThumbnailQueue {
    /// Something in this scene changed.
    pub fn mark(&mut self, scene: &str, now: Instant) {
        let soon = now + SETTLE;
        match self.due.get_mut(scene) {
            Some(due) => *due = soon.min(*due),
            None => {
                self.due.insert(scene.to_owned(), soon);
            }
        }
    }

    /// The scene to capture now, if any: the one waiting longest.
    pub fn next<'a>(
        &mut self,
        scenes: impl Iterator<Item = &'a str>,
        now: Instant,
    ) -> Option<String> {
        if self.last.is_some_and(|last| now < last + MIN_GAP) {
            return None;
        }
        let scenes: Vec<&str> = scenes.collect();
        self.due.retain(|name, _| scenes.contains(&name.as_str()));
        let (scene, due) = scenes
            .iter()
            .map(|scene| (*scene, self.due.get(*scene).copied()))
            .min_by_key(|(_, due)| *due)?;
        if due.is_some_and(|due| now < due) {
            return None;
        }
        self.last = Some(now);
        self.due.insert(scene.to_owned(), now + MAX_AGE);
        Some(scene.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_come_first_and_the_rest_every_fifteen_seconds() {
        let mut queue = ThumbnailQueue::default();
        let scenes = || ["A", "B"].into_iter();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert_eq!(queue.next(scenes(), at(0)).as_deref(), Some("A"));
        assert_eq!(queue.next(scenes(), at(100)), None, "not in a burst");
        assert_eq!(queue.next(scenes(), at(900)).as_deref(), Some("B"));
        assert_eq!(queue.next(scenes(), at(5000)), None, "nothing changed");

        queue.mark("B", at(5000));
        assert_eq!(queue.next(scenes(), at(5100)), None, "settles first");
        queue.mark("B", at(5200));
        assert_eq!(queue.next(scenes(), at(5300)).as_deref(), Some("B"));

        assert_eq!(queue.next(scenes(), at(15_000)).as_deref(), Some("A"));
        assert_eq!(queue.next(scenes(), at(20_000)), None);
        assert_eq!(queue.next(scenes(), at(20_300)).as_deref(), Some("B"));
        assert_eq!(queue.next(std::iter::empty(), at(40_000)), None);
    }
}
