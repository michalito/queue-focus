use qf_core::sync::{ClockSample, FOCUS_TTL_SECS, FRESH_SECS};

/// The time this server goes by: the wall clock's as it starts, and from
/// there a second each second. Set the machine's clock, and it neither jumps
/// nor stands still. That it is then not the time of day matters to nobody:
/// only what lies between two times does.
///
/// It holds the time last set, in place of the wall clock's, and the boot
/// clock's then.
pub(crate) struct ServerClock(ClockSample);
impl ServerClock {
    /// `saved` is the last time saved, by this server or another.
    pub(crate) fn start(saved: u64, now: ClockSample) -> Self {
        Self(if now.wall >= saved {
            now
        } else {
            // A clock that is behind does not tell how long nobody was here.
            // Long enough, then, for every deadline set by then to have
            // passed: a client sets the last one when what it knows is about
            // to be too old.
            ClockSample {
                wall: saved + FRESH_SECS + FOCUS_TTL_SECS,
                ..now
            }
        })
    }

    /// The time, never before one it gave earlier, nor before `saved`.
    pub(crate) fn time(&mut self, saved: u64, now: ClockSample) -> u64 {
        let time = self.0.wall + now.seconds_since(self.0).unwrap_or(0);
        // The other server on this file, as one takes over, may be ahead.
        if saved > time {
            self.0 = ClockSample { wall: saved, ..now };
        }
        time.max(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(wall: u64, seconds: u64) -> ClockSample {
        ClockSample {
            wall,
            boot: seconds * 1_000_000_000,
        }
    }

    /// The machine's clock put right, by an hour either way, moves no
    /// deadline.
    #[test]
    fn it_goes_on_by_itself() {
        let mut clock = ServerClock::start(900, at(1000, 50));
        assert_eq!(clock.time(900, at(1000, 50)), 1000);
        assert_eq!(clock.time(1000, at(4607, 57)), 1007);
        assert_eq!(clock.time(1007, at(10, 58)), 1008);
    }

    /// Also when nobody asks until the wall clock has passed the saved time.
    #[test]
    fn started_behind_it_lets_every_deadline_pass_and_goes_on() {
        let mut clock = ServerClock::start(5000, at(4982, 3));
        assert_eq!(clock.time(5000, at(5003, 24)), 5036);
        assert_eq!(clock.time(5036, at(5004, 25)), 5037);
    }

    /// It does not wait for the time to catch up with another server's.
    #[test]
    fn it_goes_on_from_a_time_another_server_gave() {
        let mut clock = ServerClock::start(900, at(1000, 50));
        assert_eq!(clock.time(1012, at(1001, 51)), 1012);
        assert_eq!(clock.time(1012, at(1002, 52)), 1013);
    }
}
