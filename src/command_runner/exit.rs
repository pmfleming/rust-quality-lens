//! Pausing between checks on a running child without sleeping past its exit.
use std::process::Child;
use std::time::Duration;

/// Longest pause between two checks of a running child: its exit, the
/// timeout and the output limit.
pub(super) const LONGEST_PAUSE: Duration = Duration::from_millis(10);

/// Ends a pause as soon as the child exits where the platform can tell (a
/// pidfd on Linux). Pauses start at 1 ms and double up to [`LONGEST_PAUSE`],
/// so where they are plain sleeps a short command is not charged 10 ms.
pub(super) struct ExitWatch {
    #[cfg(target_os = "linux")]
    pidfd: Option<rustix::fd::OwnedFd>,
    next: Duration,
}

impl ExitWatch {
    pub(super) fn new(child: &Child) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = child;
        Self {
            // The child is not reaped before the watch ends, so its PID
            // cannot be reused meanwhile.
            #[cfg(target_os = "linux")]
            pidfd: rustix::process::Pid::from_raw(child.id() as i32).and_then(|pid| {
                rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()).ok()
            }),
            next: Duration::from_millis(1),
        }
    }

    /// Returns after the next pause, or as soon as the child has exited.
    pub(super) fn pause(&mut self) {
        let pause = self.next;
        self.next = (pause * 2).min(LONGEST_PAUSE);
        #[cfg(target_os = "linux")]
        if let Some(pidfd) = &self.pidfd
            && let Ok(timeout) = rustix::event::Timespec::try_from(pause)
        {
            use rustix::event::{PollFd, PollFlags, poll};
            // A pidfd becomes readable when its process exits; an
            // interrupted poll falls back to sleeping.
            if poll(&mut [PollFd::new(pidfd, PollFlags::IN)], Some(&timeout)).is_ok() {
                return;
            }
        }
        std::thread::sleep(pause);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ExitWatch, LONGEST_PAUSE};
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn pauses_grow_to_the_longest_and_end_when_the_child_exits() -> anyhow::Result<()> {
        let mut child = Command::new("sleep").arg("5").spawn()?;
        let mut watch = ExitWatch::new(&child);
        let mut pauses = Vec::new();
        for _ in 0..6 {
            pauses.push(watch.next);
            watch.pause();
        }
        let ms = Duration::from_millis;
        assert_eq!(pauses, [ms(1), ms(2), ms(4), ms(8), ms(10), ms(10)]);
        assert_eq!(watch.next, LONGEST_PAUSE);
        child.kill()?;
        let killed = Instant::now();
        // Twenty sleeps would take 200 ms; a pidfd wakes each at once.
        for _ in 0..20 {
            watch.pause();
        }
        let waited = killed.elapsed();
        child.wait()?;
        if cfg!(target_os = "linux") {
            assert!(waited < ms(100), "{waited:?}");
        }
        Ok(())
    }
}
