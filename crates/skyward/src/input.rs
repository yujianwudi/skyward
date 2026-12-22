use anyhow::{anyhow, Context, Result};
use evdev::raw_stream::RawDevice;
use evdev::{AbsoluteAxisCode, EventSummary, InputEvent, KeyCode, PropType, SynchronizationCode};
use skyward_config::{Touch as TouchConfig, Write};
use skyward_sys::sleep::Wakeful;
use skyward_ui::app::{Key, Touch};
use skyward_ui::slots::Slots;
use std::ffi::CString;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub enum Event {
    /// A touch and when the panel reported it, on [`monotonic_ms`]'s clock.
    Touch(Touch, u64),
    /// A button going down, or coming back up.
    Key(Key, bool),
}

/// Milliseconds on the monotonic clock, which the touch panel stamps its
/// events with.
pub fn monotonic_ms() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    assert_eq!(rc, 0, "read the monotonic clock");
    ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

const KEYS: [KeyCode; 4] = [KeyCode::KEY_POWER, KeyCode::KEY_VOLUMEUP, KeyCode::KEY_VOLUMEDOWN, KeyCode::KEY_BACK];

fn key_of(code: KeyCode) -> Option<Key> {
    match code {
        KeyCode::KEY_POWER => Some(Key::Power),
        KeyCode::KEY_VOLUMEUP => Some(Key::VolumeUp),
        KeyCode::KEY_VOLUMEDOWN => Some(Key::VolumeDown),
        KeyCode::KEY_BACK => Some(Key::Back),
        _ => None,
    }
}

/// A device read failed because it was unplugged.
fn gone(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENODEV)
}

/// Each slot's value of a multitouch axis. The kernel keeps multitouch
/// values per slot, apart from the axis state the ABS queries return, and
/// hands them out through EVIOCGMTSLOTS: the axis code, then one value per
/// slot.
fn slot_values(dev: &RawDevice, axis: AbsoluteAxisCode, slots: usize) -> io::Result<Vec<i32>> {
    let mut buf = vec![0i32; 1 + slots];
    buf[0] = i32::from(axis.0);
    // _IOC(_IOC_READ, 'E', 0x0a, size)
    let request = (2u32 << 30) | (((buf.len() * 4) as u32) << 16) | (u32::from(b'E') << 8) | 0x0a;
    if unsafe { libc::ioctl(dev.as_raw_fd(), request as _, buf.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(buf.split_off(1))
}

/// The direct-touch panel: every finger it follows, each in a slot of its
/// own (multitouch protocol B).
struct Panel {
    dev: RawDevice,
    path: PathBuf,
    x_range: (i32, i32),
    y_range: (i32, i32),
    slots: Slots,
    /// The kernel dropped events that were not read in time; what arrives
    /// up to the next report is incomplete.
    dropped: bool,
}

impl Panel {
    fn new(path: PathBuf, dev: RawDevice) -> Result<Self> {
        let mut x_range = None;
        let mut y_range = None;
        let mut slots = 1;
        for (axis, info) in dev.get_absinfo().context("read touch axis ranges")? {
            match axis {
                AbsoluteAxisCode::ABS_MT_POSITION_X => x_range = Some((info.minimum(), info.maximum())),
                AbsoluteAxisCode::ABS_MT_POSITION_Y => y_range = Some((info.minimum(), info.maximum())),
                AbsoluteAxisCode::ABS_MT_SLOT => slots = info.maximum() as usize + 1,
                _ => {}
            }
        }
        let x_range = x_range.ok_or_else(|| anyhow!("touch panel reports no X range"))?;
        let y_range = y_range.ok_or_else(|| anyhow!("touch panel reports no Y range"))?;
        // Stamp events with the clock the UI keeps time by: how fast a
        // finger moved when it lifted is measured from these stamps.
        // EVIOCSCLOCKID: _IOW('E', 0xa0, int)
        let request = (1u32 << 30) | (4u32 << 16) | (u32::from(b'E') << 8) | 0xa0;
        let clock: libc::c_int = libc::CLOCK_MONOTONIC;
        if unsafe { libc::ioctl(dev.as_raw_fd(), request as _, &clock) } < 0 {
            return Err(io::Error::last_os_error()).context("stamp touch events with the monotonic clock");
        }
        set_nonblocking(dev.as_raw_fd()).context("make touch non-blocking")?;
        let mut panel = Panel { dev, path, x_range, y_range, slots: Slots::new(slots), dropped: false };
        // The kernel drops a position equal to the one a slot already holds,
        // so a touch landing where the last one lifted carries no position;
        // start from what the panel holds now.
        panel.resync().context("read the touch state")?;
        let _ = skyward_sys::kmsg(&format!(
            "bound touch panel {} ({}), axes {x_range:?} x {y_range:?}, {slots} slots",
            panel.path.display(), panel.dev.name().unwrap_or("?")
        ));
        Ok(panel)
    }

    /// Read the current slot and every slot's finger back from the panel.
    fn resync(&mut self) -> io::Result<()> {
        let count = self.slots.count();
        let current = self.dev.get_abs_state()?[usize::from(AbsoluteAxisCode::ABS_MT_SLOT.0)].value as usize;
        let contacts = slot_values(&self.dev, AbsoluteAxisCode::ABS_MT_TRACKING_ID, count)?;
        let xs = slot_values(&self.dev, AbsoluteAxisCode::ABS_MT_POSITION_X, count)?;
        let ys = slot_values(&self.dev, AbsoluteAxisCode::ABS_MT_POSITION_Y, count)?;
        self.slots.restore(current, &contacts, &xs, &ys);
        Ok(())
    }

    fn read(&mut self, w: f32, h: f32, out: &mut Vec<Event>) -> io::Result<()> {
        let events: Vec<InputEvent> = match self.dev.fetch_events() {
            Ok(events) => events.collect(),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        };
        for e in events {
            match e.destructure() {
                // Skip to the next report and read the state back there.
                EventSummary::Synchronization(_, SynchronizationCode::SYN_DROPPED, _) => self.dropped = true,
                EventSummary::Synchronization(_, SynchronizationCode::SYN_REPORT, _) => {
                    if std::mem::take(&mut self.dropped) {
                        self.resync()?;
                    }
                    let time = e.as_ref().time;
                    let at = time.tv_sec as u64 * 1000 + time.tv_usec as u64 / 1000;
                    let span = |r: (i32, i32)| (r.1 - r.0).max(1) as f32;
                    let (x_range, y_range) = (self.x_range, self.y_range);
                    let place = |x: i32, y: i32| ((x - x_range.0) as f32 / span(x_range) * w, (y - y_range.0) as f32 / span(y_range) * h);
                    out.extend(self.slots.report(place).into_iter().map(|touch| Event::Touch(touch, at)));
                }
                _ if self.dropped => {}
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_SLOT, v) => self.slots.select(v as usize),
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_TRACKING_ID, v) => self.slots.contact(v),
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_POSITION_X, v) => self.slots.x(v),
                EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_MT_POSITION_Y, v) => self.slots.y(v),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Some controllers reset their switches while the panel wakes. An unreadable
/// switch is write-only; do not wait for it to echo the setting.
fn arm(writes: &[Write]) -> Result<()> {
    for w in writes {
        for attempt in 0..3 {
            fs::write(&w.path, &w.value).with_context(|| format!("write {} to {}", w.value, w.path))?;
            let Ok(held) = fs::read_to_string(&w.path) else { break };
            if held.trim() == w.value.trim() {
                break;
            }
            if attempt == 2 {
                let _ = skyward_sys::kmsg(&format!("touchscreen did not keep {} at {}", w.value, w.path));
            } else {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    Ok(())
}

/// The touchscreen and the hardware buttons. /dev/input is watched, so a
/// device that shows up later, such as a touch panel whose driver module
/// loads after the UI starts, is picked up when it appears.
pub struct Inputs {
    watch: OwnedFd,
    /// The watch and every device taken in: a touch or a key press keeps
    /// the phone awake until it is read.
    wakeful: Wakeful,
    panel: Option<Panel>,
    buttons: Vec<(PathBuf, RawDevice)>,
    touch: TouchConfig,
    refresh: crate::input_refresh::Refresh,
    rearm_at: Option<Instant>,
    w: f32,
    h: f32,
}

impl Inputs {
    pub fn open(w: u32, h: u32, touch: &TouchConfig) -> Result<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error()).context("create inotify instance");
        }
        let watch = unsafe { OwnedFd::from_raw_fd(fd) };
        let dir = CString::new("/dev/input")?;
        // IN_ATTRIB too: ueventd sets a node's owner and mode right after
        // creating it, and the node may only open once that is done.
        if unsafe { libc::inotify_add_watch(fd, dir.as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_DELETE) } < 0 {
            return Err(io::Error::last_os_error()).context("watch /dev/input");
        }
        let wakeful = Wakeful::new()?;
        wakeful.add(fd)?;
        let mut inputs = Inputs {
            watch,
            wakeful,
            panel: None,
            buttons: Vec::new(),
            touch: touch.clone(),
            refresh: Default::default(),
            rearm_at: None,
            w: w as f32,
            h: h as f32,
        };
        inputs.scan()?;
        if inputs.panel.is_none() {
            let _ = skyward_sys::kmsg(&format!(
                "waiting for touch panel {} under /dev/input",
                touch.input_name.as_deref().unwrap_or("(automatic)")
            ));
        }
        Ok(inputs)
    }

    /// Only descriptors actually in use own an event number. A replacement
    /// can appear before the old descriptor reports ENODEV, even at a path
    /// previously used by a device we ignored.
    fn scan(&mut self) -> Result<()> {
        for (path, dev) in evdev::raw_stream::enumerate() {
            if self.panel.as_ref().is_some_and(|p| p.path == path) || self.buttons.iter().any(|(p, _)| p == &path) {
                continue;
            }
            let direct = dev.properties().contains(PropType::DIRECT);
            let mt = dev
                .supported_absolute_axes()
                .is_some_and(|a| a.contains(AbsoluteAxisCode::ABS_MT_POSITION_X) && a.contains(AbsoluteAxisCode::ABS_MT_POSITION_Y));
            let keys = dev.supported_keys().is_some_and(|k| KEYS.iter().any(|c| k.contains(*c)));
            if direct && mt {
                // Both digitizers on madrid and hongkong are DIRECT. Do not
                // take the rear one as either the touchscreen or buttons.
                if self.panel.is_some() || !self.touch.accepts_panel(dev.name(), direct, mt) {
                    continue;
                }
                let panel = match Panel::new(path, dev) {
                    Err(e) if e.downcast_ref::<io::Error>().is_some_and(gone) => continue,
                    other => other?,
                };
                self.wakeful.add(panel.dev.as_raw_fd())?;
                self.panel = Some(panel);
                arm(&self.touch.writes)?;
            } else if keys {
                set_nonblocking(dev.as_raw_fd()).context("make buttons non-blocking")?;
                self.wakeful.add(dev.as_raw_fd())?;
                self.buttons.push((path, dev));
            }
        }
        Ok(())
    }

    /// Empty the watch's queue; true when /dev/input changed.
    fn changed(&self) -> Result<bool> {
        let mut buf = [0u8; 4096];
        let mut any = false;
        loop {
            let n = unsafe { libc::read(self.watch.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n >= 0 {
                any = true;
                continue;
            }
            let err = io::Error::last_os_error();
            match err.kind() {
                ErrorKind::WouldBlock => return Ok(any),
                ErrorKind::Interrupted => continue,
                _ => return Err(err).context("read /dev/input changes"),
            }
        }
    }

    /// Whether a touch panel has come up.
    pub fn has_panel(&self) -> bool {
        self.panel.is_some()
    }

    /// A driver can restore its defaults after the display is already on.
    /// Repeat the writes on a later turn without holding up input or leaving
    /// a background writer behind when a panel goes away.
    pub fn rearm(&mut self) {
        if self.panel.is_some() && !self.touch.writes.is_empty() {
            self.rearm_at = Some(Instant::now() + Duration::from_millis(250));
            if let Err(e) = arm(&self.touch.writes) {
                let _ = skyward_sys::kmsg(&format!("touchscreen wake settings: {e:#}"));
            }
        }
    }

    /// Readable while a device has something queued, or /dev/input changed.
    pub fn fd(&self) -> RawFd {
        self.wakeful.fd()
    }

    /// Everything the devices have queued, as touches and key presses.
    pub fn read(&mut self) -> Result<Vec<Event>> {
        // Drain the old descriptors before scanning for reused event numbers.
        let notified = self.changed()?;
        let mut lost = false;
        let mut out = Vec::new();
        if let Some(panel) = &mut self.panel {
            let removed = match panel.read(self.w, self.h, &mut out) {
                Ok(()) => notified && !panel.path.exists(),
                Err(e) if gone(&e) => true,
                Err(e) => return Err(e).context("read touch events"),
            };
            if removed {
                eprintln!("input {}: removed", panel.path.display());
                // The fingers it followed lift with it.
                let at = monotonic_ms();
                out.extend(panel.slots.lift_all().into_iter().map(|touch| Event::Touch(touch, at)));
                self.panel = None;
                self.rearm_at = None;
                lost = true;
            }
        }
        let mut removed = Vec::new();
        for (i, (path, b)) in self.buttons.iter_mut().enumerate() {
            match b.fetch_events() {
                Ok(events) => {
                    // The kernel's own repeats of a key held are left out;
                    // the UI times its own.
                    for e in events {
                        if let EventSummary::Key(_, code, value @ (0 | 1)) = e.destructure()
                            && let Some(k) = key_of(code)
                        {
                            out.push(Event::Key(k, value == 1));
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) if gone(&e) => {
                    eprintln!("input {}: removed", path.display());
                    removed.push(i);
                }
                Err(e) => return Err(e).context("read button events"),
            }
        }
        for i in removed.into_iter().rev() {
            self.buttons.remove(i);
            lost = true;
        }
        let now = Instant::now();
        let missing = self.panel.is_none() || self.buttons.is_empty();
        if self.refresh.due(now, notified, lost, missing) {
            self.scan()?;
        }
        if self.rearm_at.is_some_and(|at| now >= at) {
            self.rearm_at = None;
            if let Err(e) = arm(&self.touch.writes) {
                let _ = skyward_sys::kmsg(&format!("touchscreen wake settings: {e:#}"));
            }
        }
        Ok(out)
    }
}
