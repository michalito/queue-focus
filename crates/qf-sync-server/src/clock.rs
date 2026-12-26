use qf_core::sync::ClockSample;
use std::io;

/// Read the machine's clocks, the wall clock first: a pause before the other is
/// read must not make a time counted from the two run ahead.
pub(crate) fn now() -> io::Result<ClockSample> {
    let wall = qf_core::unix_now();
    let boot = ClockSample::now()?.boot;
    Ok(ClockSample { wall, boot })
}

/// The time this server goes by: the machine's, but where that is set back,
/// it goes on by itself, a second each second.
///
/// It holds the time it goes on from, in place of the wall clock's, and the
/// boot clock's then.
#[derive(Clone, Copy)]
pub(crate) struct ServerClock(ClockSample);
impl ServerClock {
    /// `saved` is the last time saved, by this server or another.
    pub(crate) fn start(saved: u64, now: ClockSample) -> Self {
        Self(ClockSample { wall: saved, ..now })
    }

    /// The time, never before one it gave earlier, nor before `saved`. `now`
    /// has to be from after `saved` was read, or the time would run ahead by
    /// what lay between.
    pub(crate) fn time(&mut self, saved: u64, now: ClockSample) -> u64 {
        let count = self.0.wall + now.seconds_since(self.0).unwrap_or(0);
        let time = count.max(now.wall).max(saved);
        // Not otherwise, or each call would lose a part of a second.
        if time > count {
            self.0 = ClockSample { wall: time, ..now };
        }
        time
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(wall: u64, milliseconds: u64) -> ClockSample {
        ClockSample {
            wall,
            boot: milliseconds * 1_000_000,
        }
    }

    #[test]
    fn it_follows_the_machine_s_clock_but_never_back() {
        let mut clock = ServerClock::start(900, at(1000, 50_000));
        assert_eq!(clock.time(900, at(1000, 50_000)), 1000);
        assert_eq!(clock.time(1000, at(1007, 57_000)), 1007);
        assert_eq!(clock.time(1007, at(10, 58_000)), 1008, "set back");
        assert_eq!(clock.time(1007, at(12, 60_000)), 1010);
        assert_eq!(clock.time(1010, at(4000, 61_000)), 4000, "set forward");
        assert_eq!(clock.time(4000, at(20, 62_000)), 4001);
    }

    /// Asked more than once a second, it still counts every second.
    #[test]
    fn it_loses_no_part_of_a_second() {
        let mut clock = ServerClock::start(1000, at(10, 0));
        for tenths in 1..=100 {
            let time = clock.time(1000, at(10, tenths * 100));
            assert_eq!(time, 1000 + tenths / 10);
        }
    }

    /// From its start on, also when nobody asks until later.
    #[test]
    fn started_behind_the_saved_time_it_goes_on_from_there() {
        let mut clock = ServerClock::start(5000, at(4982, 3_000));
        assert_eq!(clock.time(5000, at(4992, 13_000)), 5010);
    }

    #[test]
    fn it_goes_on_from_a_later_time_another_server_saved() {
        let mut clock = ServerClock::start(900, at(1000, 50_000));
        assert_eq!(clock.time(1012, at(1001, 51_000)), 1012);
        assert_eq!(clock.time(1012, at(1002, 52_000)), 1013);
    }
}
