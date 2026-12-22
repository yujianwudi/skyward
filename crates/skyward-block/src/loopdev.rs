//! Mount a read-only region of a file, or an independent copy when a
//! loop device would keep an installed system partition busy during OTA.

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub use imp::*;

#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
mod imp {
    use anyhow::{ensure, Context, Result};
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::path::{Path, PathBuf};

    const CONTROL: &str = "/dev/loop-control";

    const GET_FREE: u32 = 0x4C82;
    const CONFIGURE: u32 = 0x4C0A;

    const READ_ONLY: u32 = 1;
    const AUTOCLEAR: u32 = 4;

    // Only devices that need an independent VNDK copy opt in. Bound the
    // RAM used even if the bundle has an invalid size in its directory.
    const MAX_IMAGE: u64 = 256 * 1024 * 1024;

    /// Every field is a plain number or a run of bytes, so the request is
    /// made by zeroing it and filling in what matters.
    #[repr(C)]
    struct Info {
        device: u64,
        inode: u64,
        rdevice: u64,
        offset: u64,
        size_limit: u64,
        number: u32,
        encrypt_type: u32,
        encrypt_key_size: u32,
        flags: u32,
        file_name: [u8; 64],
        crypt_name: [u8; 64],
        encrypt_key: [u8; 32],
        init: [u64; 2],
    }

    #[repr(C)]
    struct Config {
        fd: u32,
        block_size: u32,
        info: Info,
        reserved: [u64; 8],
    }

    /// A loop holds its backing file even when no process has that file
    /// open. Give it an immutable, independent copy, not a file on e.g.
    /// system_ext that services::pin cannot see in any process's mappings.
    fn memory_image(payload: impl Read, length: u64) -> Result<File> {
        ensure!((1..=MAX_IMAGE).contains(&length) && length.is_multiple_of(512), "invalid APEX image size: {length}");
        let fd = unsafe { libc::memfd_create(c"skyward-apex".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
        if fd < 0 {
            return Err(io::Error::last_os_error()).context("create APEX image in memory");
        }
        // SAFETY: memfd_create returned a new descriptor owned by us.
        let mut file = unsafe { File::from_raw_fd(fd) };
        // Read through EOF for the ZIP reader's checksum, without allowing
        // an inconsistent entry to copy an unbounded amount of data.
        let copied = io::copy(&mut payload.take(length + 1), &mut file).context("copy APEX image into memory")?;
        ensure!(copied == length, "expected {length} bytes in APEX image, got {copied}");
        let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 {
            return Err(io::Error::last_os_error()).context("seal APEX image");
        }
        Ok(file)
    }

    /// Keep the loop descriptor open until the mount owns a reference.
    /// AUTOCLEAR then releases it on unmount, or immediately on failure.
    pub fn with_image<T>(payload: impl Read, length: u64, mount: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        let backing = memory_image(payload, length)?;
        with_file(&backing, 0, length, mount)
    }

    /// Use the original file directly when no independent copy is needed.
    pub fn with_file<T>(backing: &File, offset: u64, length: u64, mount: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
        let control = File::open(CONTROL).with_context(|| format!("open {CONTROL}"))?;
        let number = unsafe { libc::ioctl(control.as_raw_fd(), GET_FREE as libc::Ioctl) };
        if number < 0 {
            return Err(std::io::Error::last_os_error()).context("ask for a free loop device");
        }
        let path = free_device(number as u32)?;
        let device = File::options()
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("open {}", path.display()))?;
        let mut config: Config = unsafe { std::mem::zeroed() };
        config.fd = backing.as_raw_fd() as u32;
        config.info.offset = offset;
        config.info.size_limit = length;
        config.info.flags = READ_ONLY | AUTOCLEAR;
        if unsafe { libc::ioctl(device.as_raw_fd(), CONFIGURE as libc::Ioctl, &mut config) } < 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| format!("point {} at the APEX image", path.display()));
        }
        mount(&path)
    }

    /// Where the kernel put the loop device it just handed out: Android
    /// keeps its block devices in their own directory.
    fn free_device(number: u32) -> Result<PathBuf> {
        for dir in ["/dev/block", "/dev"] {
            let path = Path::new(dir).join(format!("loop{number}"));
            if path.exists() {
                return Ok(path);
            }
        }
        anyhow::bail!("the kernel handed out loop device {number}, which is in neither /dev/block nor /dev")
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::FileExt;

        #[test]
        fn backing_is_independent_and_immutable() {
            let mut source = vec![0x5a; 8192];
            let file = memory_image(&source[..], source.len() as u64).unwrap();
            source.fill(0);
            let mut bytes = [0; 8192];
            file.read_exact_at(&mut bytes, 0).unwrap();
            assert_eq!(bytes, [0x5a; 8192]);
            assert!(file.write_at(&[1], 0).is_err());
            assert!(file.set_len(0).is_err());
            assert!(file.set_len(16384).is_err());
        }

        #[test]
        fn invalid_or_incomplete_images_never_reach_loop_setup() {
            for size in [0, 513, MAX_IMAGE + 512, u64::MAX] {
                assert!(memory_image(io::repeat(0), size).is_err());
            }
            for bytes in [511, 513] {
                let result = with_image(io::repeat(0).take(bytes), 512, |_| -> Result<()> { panic!("mounted a bad image") });
                assert!(result.unwrap_err().to_string().contains("expected 512 bytes"));
            }
        }
    }
}
