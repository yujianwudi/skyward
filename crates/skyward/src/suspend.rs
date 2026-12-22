//! Android's stable wake-lock interface for vendor services in recovery.
//! The installed framework and recovery may have incompatible Binder
//! directories. Use recovery's own Binder and kernel wake-event handling,
//! not the installed system's suspend loop or its private control services.

use skyward_binder::parcel::{Parcel, Reader};
use skyward_binder::serve::{Object, Objects};
use skyward_binder::status::{self, Refusal};
use std::sync::{Arc, Mutex, Weak};

pub const SERVICE: &str = "android.system.suspend.ISystemSuspend/default";
const SUSPEND: &str = "android.system.suspend.ISystemSuspend";
const LOCK: &str = "android.system.suspend.IWakeLock";
// AOSP system/hardware/interfaces/suspend/aidl/aidl_api/android.system.suspend/1
const HASH: &str = "082a58c2505b703702f34ab8abcb1d1b5e890be4";

struct Suspend<C, H> {
    objects: Weak<Objects<C>>,
    acquire: fn() -> anyhow::Result<H>,
}

impl<C: 'static, H: Send + 'static> Object<C> for Suspend<C, H> {
    fn interface(&self) -> &'static str {
        SUSPEND
    }

    fn version(&self) -> i32 {
        1
    }

    fn hash(&self) -> &'static str {
        HASH
    }

    fn call(&self, _: &C, code: u32, read: &mut Reader) -> Result<Option<Parcel>, Refusal> {
        const ACQUIRE_WAKE_LOCK: u32 = 1;
        if code != ACQUIRE_WAKE_LOCK {
            return Ok(None);
        }
        // Both PARTIAL and FULL prevent system suspend. The name is
        // diagnostic only: never use client text as a kernel command.
        if !matches!(read.i32(), Ok(0 | 1)) {
            return Err(Refusal::illegal_argument("invalid wake lock type"));
        }
        read.string().map_err(|_| Refusal::illegal_argument("missing wake lock name"))?;
        let objects = self.objects.upgrade().ok_or_else(|| Refusal::illegal_state("wake lock service stopped"))?;
        let held = (self.acquire)().map_err(|e| Refusal::illegal_state(format!("acquire wake lock: {e:#}")))?;
        let number = objects.lend(Arc::new(WakeLock(Mutex::new(Some(held)))));
        let mut reply = status::went_through();
        reply.object(number);
        Ok(Some(reply))
    }
}

/// Each caller owns an independent hold. Its last Binder reference
/// dropping releases it even if the caller died before sending release.
struct WakeLock<H>(Mutex<Option<H>>);

impl<C, H: Send> Object<C> for WakeLock<H> {
    fn interface(&self) -> &'static str {
        LOCK
    }

    fn version(&self) -> i32 {
        1
    }

    fn hash(&self) -> &'static str {
        HASH
    }

    fn call(&self, _: &C, code: u32, _: &mut Reader) -> Result<Option<Parcel>, Refusal> {
        const RELEASE: u32 = 1;
        if code != RELEASE {
            return Ok(None);
        }
        self.0.lock().expect("only taking a wake lock").take();
        Ok(Some(status::went_through()))
    }
}

/// An unread EPOLLWAKEUP event keeps wakeup_count from settling, as it
/// does for recovery's input events. Closing the epoll set and its source
/// releases the hold, including if recovery itself exits unexpectedly.
#[cfg(target_os = "android")]
fn hold() -> anyhow::Result<(skyward_sys::sleep::Wakeful, std::os::unix::net::UnixStream)> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    let wake = skyward_sys::sleep::Wakeful::new()?;
    let (reader, mut writer) = UnixStream::pair()?;
    wake.add(reader.as_raw_fd())?;
    writer.write_all(&[1])?;
    Ok((wake, reader))
}

#[cfg(target_os = "android")]
pub fn start() -> anyhow::Result<()> {
    use anyhow::Context;
    use skyward_binder::{driver::Binder, service};

    let objects = Arc::new(Objects::default());
    let binder = Arc::new(Binder::serving(objects.clone())?);
    if service::find(&binder, SERVICE)?.is_some() {
        return Ok(());
    }
    let number = objects.keep(Arc::new(Suspend { objects: Arc::downgrade(&objects), acquire: hold }));
    service::add(&binder, SERVICE, number)?;
    std::thread::Builder::new().name("wake-locks".into()).spawn(move || {
        let Err(e) = binder.serve();
        let _ = skyward_sys::kmsg(&format!("wake-lock service stopped: {e:#}"));
    }).context("start the wake-lock service thread")?;
    skyward_sys::kmsg(&format!("{SERVICE} is served by recovery"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyward_binder::parcel::Payload;
    use skyward_binder::serve::Answer;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static HELD: AtomicUsize = AtomicUsize::new(0);
    struct Hold;
    impl Drop for Hold {
        fn drop(&mut self) {
            HELD.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn reply(objects: &Objects<()>, number: u64, call: Parcel) -> Parcel {
        let Answer::Reply(reply) = objects.answer(&(), number, 1, call.bytes()) else { panic!("no reply") };
        reply
    }

    fn request(kind: i32) -> Parcel {
        let mut call = Parcel::call(SUSPEND);
        call.i32(kind);
        call.string("test");
        call
    }

    #[test]
    fn wake_locks_last_until_release_or_client_exit() {
        assert_eq!(SERVICE, format!("{SUSPEND}/default"));
        let objects = Arc::new(Objects::default());
        let service = objects.keep(Arc::new(Suspend {
            objects: Arc::downgrade(&objects),
            acquire: || {
                HELD.fetch_add(1, Ordering::SeqCst);
                Ok(Hold)
            },
        }));
        let get = |kind| {
            let parcel = reply(&objects, service, request(kind));
            status::ok(&mut Reader::new(parcel.bytes())).unwrap();
            let [offset] = parcel.addresses() else { panic!("expected one wake lock") };
            let at = *offset as usize + 8;
            u64::from_le_bytes(parcel.bytes()[at..at + 8].try_into().unwrap())
        };
        let (a, b) = (get(0), get(1));
        assert_ne!(a, b);
        assert_eq!(HELD.load(Ordering::SeqCst), 2);
        for _ in 0..2 {
            reply(&objects, a, Parcel::call(LOCK));
            assert_eq!(HELD.load(Ordering::SeqCst), 1);
        }
        objects.let_go(&(), a);
        objects.let_go(&(), b);
        assert_eq!(HELD.load(Ordering::SeqCst), 0);
        assert!(!objects.serves(b));
    }

    #[test]
    fn malformed_calls_and_kernel_failures_do_not_return_a_lock() {
        let objects = Arc::new(Objects::default());
        let service = objects.keep(Arc::new(Suspend::<(), ()> {
            objects: Arc::downgrade(&objects),
            acquire: || anyhow::bail!("no kernel wake event"),
        }));
        for call in [Parcel::call(SUSPEND), request(2), request(0)] {
            let parcel = reply(&objects, service, call);
            assert!(status::ok(&mut Reader::new(parcel.bytes())).is_err());
            assert!(parcel.addresses().is_empty());
        }
    }
}
