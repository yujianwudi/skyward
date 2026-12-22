//! Boot services are ordered, but only required prerequisites may stop
//! the chain. Report skipped optional hardware in the early boot log.
use anyhow::{bail, ensure, Context, Result};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

pub fn warn(stage: &str, why: &anyhow::Error) {
    #[cfg(target_os = "android")]
    let _ = skyward_sys::kmsg(&format!("startup: {stage}: {why:#}"));
    #[cfg(not(target_os = "android"))]
    eprintln!("startup: {stage}: {why:#}");
}

pub fn attempt<T>(optional: bool, stage: &str, work: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    match work() {
        Ok(value) => Ok(Some(value)),
        Err(e) if optional => {
            warn(stage, &e);
            Ok(None)
        }
        Err(e) => Err(e).with_context(|| stage.to_owned()),
    }
}

/// Limit only boot scripts, not arbitrary tools run later. Kill only the
/// process group just created, including helpers spawned by the shell.
pub fn oneshot(cmd: &mut Command, limit: Duration) -> Result<()> {
    let mut child = cmd.process_group(0).spawn().context("start boot script")?;
    let until = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().context("poll boot script")? {
            ensure!(status.success(), "boot script ended: {status}");
            return Ok(());
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // The child has not been reaped, so its PID cannot be reused.
            let pid = child.id() as libc::pid_t;
            if pid > 1 {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
            let _ = child.kill();
            // Even an uninterruptible kernel wait must not block startup.
            let _ = std::thread::Builder::new().name("boot-reaper".into()).spawn(move || child.wait());
            bail!("boot script timed out after {limit:?}");
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// Only replacing an old service delays boot. A supervisor watching an
/// already-running instance should continue waiting without a deadline.
pub fn wait_for_exit(fd: std::os::fd::RawFd, deadline: Option<Instant>) -> Result<()> {
    let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    loop {
        let timeout = match deadline {
            None => -1,
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now());
                ensure!(!left.is_zero(), "service exit timed out");
                left.as_millis().clamp(1, i32::MAX as u128) as i32
            }
        };
        match unsafe { libc::poll(&mut pfd, 1, timeout) } {
            0 => continue,
            n if n > 0 => {
                ensure!(pfd.revents & libc::POLLIN != 0, "unexpected pidfd events: {}", pfd.revents);
                return Ok(());
            }
            _ => {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error).context("wait on the pidfd");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_service_is_bounded_but_supervision_is_not() {
        use std::{io::Write, os::{fd::AsRawFd, unix::net::UnixStream}};
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let fd = reader.as_raw_fd();
        let error = wait_for_exit(fd, Some(Instant::now() + Duration::from_millis(10))).unwrap_err();
        assert!(error.to_string().contains("timed out"));
        writer.write_all(b"ready").unwrap();
        wait_for_exit(fd, Some(Instant::now() + Duration::from_secs(1))).unwrap();
        wait_for_exit(fd, None).unwrap();
    }

    #[test]
    fn only_optional_failures_allow_the_next_stage() {
        for stage in ["missing node", "service not ready"] {
            assert_eq!(attempt::<()>(true, stage, || bail!("unavailable")).unwrap(), None);
            assert!(attempt::<()>(false, stage, || bail!("unavailable")).is_err());
        }
        assert_eq!(attempt(false, "next", || Ok(42)).unwrap(), Some(42));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn boot_scripts_have_a_deadline_and_nonzero_exit_is_not_success() {
        let run = |cmd, limit| oneshot(Command::new("/bin/sh").args(["-c", cmd]), limit);
        assert!(run("exit 0", Duration::from_secs(2)).is_ok());
        assert!(run("exit 5", Duration::from_secs(2)).is_err());
        let start = Instant::now();
        assert!(run("sleep 30", Duration::from_millis(100)).unwrap_err().to_string().contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
