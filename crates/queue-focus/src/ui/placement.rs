//! Task placement, independent of GTK. Both pages read the same way — the hero
//! holding the current task, then Side, Next and Later — and differ only in
//! how those are laid out. Now is never a list: the one task in it is the hero's.
use super::Page;
use qf_core::{Bucket, Store};

pub(super) const ORDER: [Bucket; 4] = [Bucket::Now, Bucket::Side, Bucket::Next, Bucket::Later];

/// Owned snapshot of what was rendered, retained across store mutations.
#[derive(Default)]
pub(super) struct Placement {
    buckets: [Vec<u64>; 4],
}

impl Placement {
    pub fn new(store: &Store) -> Self {
        Self {
            buckets: ORDER.map(|bucket| store.in_bucket(bucket).map(|t| t.id).collect()),
        }
    }

    /// The tasks shown for a bucket, in order; for Now, the one in the hero.
    pub fn rows(&self, bucket: Bucket) -> &[u64] {
        &self.buckets[ORDER.iter().position(|b| *b == bucket).unwrap()]
    }

    pub fn visible(&self, page: Page, later_open: bool) -> Vec<u64> {
        if page == Page::Settings {
            return Vec::new();
        }
        // The board gives Later a column of its own, so it is never collapsed.
        let later_open = later_open || page == Page::Board;
        ORDER
            .into_iter()
            .filter(|bucket| *bucket != Bucket::Later || later_open)
            .flat_map(|bucket| self.rows(bucket).iter().copied())
            .collect()
    }
}

pub(super) struct Focus {
    id: u64,
    index: usize,
}

impl Focus {
    pub fn capture(order: &[u64], id: u64) -> Option<Self> {
        Some(Self {
            id,
            index: order.iter().position(|candidate| *candidate == id)?,
        })
    }

    pub fn restore(self, order: &[u64]) -> Option<u64> {
        if order.contains(&self.id) {
            Some(self.id)
        } else {
            order
                .get(self.index.min(order.len().saturating_sub(1)))
                .copied()
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Destination {
    /// The hero, or the Now heading: take over as the current task.
    Current,
    Append(Bucket),
    List {
        bucket: Bucket,
        before: Option<u64>,
    },
}

impl Destination {
    /// Ask the engine for the move. `true` once the task is in its place;
    /// a stale row is refused rather than turned into another place.
    pub fn apply(
        self,
        engine: &mut qf_core::Engine,
        id: u64,
    ) -> Result<qf_core::Submitted<bool>, qf_core::EngineError> {
        match self {
            Self::Current => engine.promote(id).map(|s| s.map(|()| true)),
            Self::Append(bucket) => engine.move_to(id, bucket, None).map(|s| s.map(|()| true)),
            Self::List { bucket, before } => engine.move_before(id, bucket, before),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qf_core::{Engine, EngineError, Submitted};
    use std::path::PathBuf;

    /// An engine on a task file of its own, holding `tasks` in order.
    struct Queue {
        dir: PathBuf,
        engine: Engine,
    }

    impl Queue {
        fn new(name: &str) -> Queue {
            let dir = std::env::temp_dir().join(format!(
                "qf-placement-{name}-{}-{}",
                std::process::id(),
                qf_core::sync::Id::new_v4()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let (engine, _) = Engine::open(&dir, || 0).unwrap();
            Queue { dir, engine }
        }

        fn add(&mut self, title: &str, bucket: Bucket) -> u64 {
            self.engine
                .update(|s| s.add(title, bucket, None))
                .unwrap()
                .value
        }

        fn ids(&self, bucket: Bucket) -> Vec<u64> {
            self.engine
                .store()
                .in_bucket(bucket)
                .map(|t| t.id)
                .collect()
        }

        /// Drop `id` on `destination` the way the windows do. `Ok(moved)`
        /// for a drop that was taken or turned down; an error for one naming
        /// a task that is not there.
        fn drop_on(&mut self, destination: Destination, id: u64) -> Result<bool, EngineError> {
            match destination.apply(&mut self.engine, id)? {
                Submitted::Applied(outcome) => Ok(outcome.value),
                Submitted::Pending(_) => panic!("a standalone queue sends nothing"),
            }
        }
    }

    impl Drop for Queue {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn both_pages_read_hero_side_next_later() {
        let mut store = Store::new();
        let next = store.add("next", Bucket::Next, None);
        let later = store.add("later", Bucket::Later, None);
        let side = store.add("side", Bucket::Side, None);
        let current = store.add("current", Bucket::Now, None);
        let p = Placement::new(&store);
        assert_eq!(p.rows(Bucket::Now), [current]);
        assert_eq!(p.rows(Bucket::Next), [next]);
        assert_eq!(p.visible(Page::Queue, false), [current, side, next]);
        assert_eq!(p.visible(Page::Queue, true), [current, side, next, later]);
        // Later has a column of its own on the board: never collapsed.
        assert_eq!(p.visible(Page::Board, false), p.visible(Page::Queue, true));
        assert!(p.visible(Page::Settings, true).is_empty());
        assert!(Placement::default().visible(Page::Queue, true).is_empty());
        // An empty Now leaves the hero blank and the lists as they were.
        let mut store = Store::new();
        let only = store.add("only", Bucket::Next, None);
        let p = Placement::new(&store);
        assert!(p.rows(Bucket::Now).is_empty());
        assert_eq!(p.visible(Page::Board, false), [only]);
    }

    /// Every way a drop can name Now does the same thing: the task takes over
    /// and the one it replaces leads Next.
    #[test]
    fn every_drop_into_now_takes_over_as_the_current_task() {
        for destination in [
            Destination::Current,
            Destination::Append(Bucket::Now),
            Destination::List {
                bucket: Bucket::Now,
                before: None,
            },
        ] {
            let mut queue = Queue::new("into-now");
            let current = queue.add("current", Bucket::Now);
            let next = queue.add("next", Bucket::Next);
            let side = queue.add("side", Bucket::Side);
            assert!(queue.drop_on(destination, side).unwrap());
            assert_eq!(queue.ids(Bucket::Now), [side]);
            assert_eq!(queue.ids(Bucket::Next), [current, next]);
            assert_eq!(
                Placement::new(queue.engine.store()).visible(Page::Queue, false),
                [side, current, next]
            );
            // The current task dropped on its own panel stays where it is.
            assert!(queue.drop_on(destination, side).unwrap());
            assert_eq!(queue.ids(Bucket::Now), [side]);
        }
        // The current task can be dragged out, which empties the hero.
        let mut queue = Queue::new("out-of-now");
        let current = queue.add("current", Bucket::Now);
        let next = queue.add("next", Bucket::Next);
        let out = Destination::List {
            bucket: Bucket::Next,
            before: Some(next),
        };
        assert!(queue.drop_on(out, current).unwrap());
        assert!(queue.engine.store().current().is_none());
        assert_eq!(queue.ids(Bucket::Next), [current, next]);
    }

    /// A row that has gone or moved since it was drawn turns the drop down,
    /// and the task stays put; a task that has gone is refused outright.
    #[test]
    fn missing_or_stale_anchors_are_rejected_without_moving_the_source() {
        let mut queue = Queue::new("stale");
        let current = queue.add("current", Bucket::Now);
        let source = queue.add("source", Bucket::Later);
        // The current task is the hero's, not a row of Next; 999 is nobody's.
        for anchor in [current, 999] {
            let stale = Destination::List {
                bucket: Bucket::Next,
                before: Some(anchor),
            };
            assert!(!queue.drop_on(stale, source).unwrap());
            assert_eq!(queue.ids(Bucket::Later), [source]);
        }
        for destination in [Destination::Append(Bucket::Later), Destination::Current] {
            assert!(matches!(
                queue.drop_on(destination, 999),
                Err(EngineError::InvalidArgument(_))
            ));
        }
        assert_eq!(queue.ids(Bucket::Now), [current]);
    }

    #[test]
    fn focus_uses_previous_position_when_a_task_leaves_the_visible_order() {
        let old = [1, 2, 3, 4];
        assert_eq!(
            Focus::capture(&old, 3).unwrap().restore(&[3, 1, 2, 4]),
            Some(3)
        );
        assert_eq!(
            Focus::capture(&old, 3).unwrap().restore(&[1, 2, 4]),
            Some(4)
        );
        assert_eq!(Focus::capture(&old, 4).unwrap().restore(&[1, 2]), Some(2));
        assert_eq!(Focus::capture(&old, 1).unwrap().restore(&[]), None);
        assert!(Focus::capture(&old, 99).is_none());
    }
}
