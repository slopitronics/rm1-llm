//! The only code that touches tablet hardware: /dev/fb0 and /dev/input/event*.
//! Linux-only; compiled on the dev machine too (so it type-checks), but only run on the rM1.
//!
//! Deliberately read-only towards display settings: we read the screen info and map the
//! framebuffer, but never call FBIOPUT_VSCREENINFO (libremarkable's constructor does, which is
//! why we don't use it while xochitl owns the screen).

use crate::app::Screen;
use crate::capture::Geometry;
use crate::panel::Rect;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::io::AsRawFd;

// --- ioctl numbers ----------------------------------------------------------------------
const FBIOGET_VSCREENINFO: u64 = 0x4600;
const FBIOGET_FSCREENINFO: u64 = 0x4602;
/// _IOW('F', 0x2E, struct mxcfb_update_data) with sizeof = 72 on armv7.
const MXCFB_SEND_UPDATE: u64 = 0x4048_462e;
/// _IOW('E', 0x90, int)
const EVIOCGRAB: u64 = 0x4004_4590;
/// _IOR('E', 0x40 + abs, struct input_absinfo) with sizeof = 24
const EVIOCGABS_BASE: u64 = 0x8018_4540;

/// _IOWR('F', 0x2F, struct mxcfb_update_marker_data) with sizeof = 8.
const MXCFB_WAIT_FOR_UPDATE_COMPLETE: u64 = 0xc008_462f;

/// rM1 waveform modes (as in libremarkable).
pub const WAVEFORM_DU: u32 = 1;
pub const WAVEFORM_GC16: u32 = 2;
pub const WAVEFORM_GC16_FAST: u32 = 3;
pub const WAVEFORM_A2: u32 = 4;
// GL16 (5) timed out waiting for completion on the rM1 (spike, 2026-12-06): not used.
const UPDATE_MODE_PARTIAL: u32 = 0;
const UPDATE_MODE_FULL: u32 = 1;
const TEMP_USE_REMARKABLE_DRAW: i32 = 0x18;

fn ioctl(fd: i32, req: u64, arg: *mut libc::c_void) -> std::io::Result<()> {
    // SAFETY: callers pass buffers sized for the request.
    let r = unsafe { libc::ioctl(fd, req as libc::Ioctl, arg) };
    if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct MxcfbRect {
    top: u32,
    left: u32,
    width: u32,
    height: u32,
}

/// Layout from the rM1 kernel's mxcfb.h (as in libremarkable, MIT).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct MxcfbUpdateData {
    update_region: MxcfbRect,
    waveform_mode: u32,
    update_mode: u32,
    update_marker: u32,
    temp: i32,
    flags: u32,
    dither_mode: i32,
    quant_bit: i32,
    alt_phys_addr: u32,
    alt_width: u32,
    alt_height: u32,
    alt_region: MxcfbRect,
}

const _: () = assert!(std::mem::size_of::<MxcfbUpdateData>() == 72);

/// The framebuffer, memory-mapped.
pub struct Fb {
    file: File,
    ptr: *mut u8,
    len: usize,
    width: u32,
    height: u32,
    stride: u32,
    marker: u32,
}

// The mapping is only used from the main thread; Send lets us build it before spawning.
unsafe impl Send for Fb {}

impl Fb {
    pub fn open(path: &str) -> std::io::Result<Fb> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let fd = file.as_raw_fd();
        let mut var = [0u8; 160];
        ioctl(fd, FBIOGET_VSCREENINFO, var.as_mut_ptr().cast())?;
        let mut fix = [0u8; 128];
        ioctl(fd, FBIOGET_FSCREENINFO, fix.as_mut_ptr().cast())?;
        let u32_at = |b: &[u8], o: usize| u32::from_ne_bytes(b[o..o + 4].try_into().unwrap());
        let (width, height, bpp) = (u32_at(&var, 0), u32_at(&var, 4), u32_at(&var, 24));
        // fb_fix_screeninfo: id[16], unsigned long smem_start, u32 smem_len, ... line_length.
        let ul = std::mem::size_of::<libc::c_ulong>();
        let smem_len = u32_at(&fix, 16 + ul) as usize;
        let line_length = u32_at(&fix, 16 + ul + 4 * 4 + 2 * 3 + 2);
        if bpp != 16 {
            return Err(std::io::Error::other(format!("unsupported bits per pixel {bpp}")));
        }
        // SAFETY: mapping the device's own memory, length from the driver.
        let ptr = unsafe {
            libc::mmap(std::ptr::null_mut(), smem_len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0)
        };
        if ptr == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Fb { file, ptr: ptr.cast(), len: smem_len, width, height, stride: line_length, marker: 1 })
    }

    /// Current pan offset (re-read at capture time, CAP-1).
    fn yoffset(&self) -> u32 {
        let mut var = [0u8; 160];
        if ioctl(self.file.as_raw_fd(), FBIOGET_VSCREENINFO, var.as_mut_ptr().cast()).is_ok() {
            u32::from_ne_bytes(var[20..24].try_into().unwrap())
        } else {
            0
        }
    }

    fn mem(&self) -> &[u8] {
        // SAFETY: ptr/len from a successful mmap that lives as long as self.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    fn mem_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above; we're the only writer in this process.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    pub fn geometry(&self) -> Geometry {
        Geometry { width: self.width, height: self.height, stride: self.stride, yoffset: self.yoffset() }
    }

    fn offset(&self, x: u32, y: u32) -> usize {
        (y as usize) * self.stride as usize + x as usize * 2
    }

    fn send_update(&mut self, r: Rect, full: bool) -> std::io::Result<()> {
        self.send_update_wave(r, full, WAVEFORM_GC16).map(|_| ())
    }

    /// Send an update with a given waveform; returns its marker (for `wait_update`).
    pub fn send_update_wave(&mut self, r: Rect, full: bool, waveform: u32) -> std::io::Result<u32> {
        let marker = self.marker;
        let mut d = MxcfbUpdateData {
            update_region: MxcfbRect { top: r.y, left: r.x, width: r.w.max(1), height: r.h.max(1) },
            waveform_mode: waveform,
            update_mode: if full { UPDATE_MODE_FULL } else { UPDATE_MODE_PARTIAL },
            update_marker: self.marker,
            temp: TEMP_USE_REMARKABLE_DRAW,
            ..Default::default()
        };
        self.marker = self.marker.wrapping_add(1).max(1);
        ioctl(self.file.as_raw_fd(), MXCFB_SEND_UPDATE, (&mut d as *mut MxcfbUpdateData).cast())?;
        Ok(marker)
    }

    /// Block until the update with `marker` has finished on the panel.
    pub fn wait_update(&mut self, marker: u32) -> std::io::Result<()> {
        let mut m = [marker, 0u32];
        ioctl(self.file.as_raw_fd(), MXCFB_WAIT_FOR_UPDATE_COMPLETE, m.as_mut_ptr().cast())
    }
}

impl Drop for Fb {
    fn drop(&mut self) {
        // SAFETY: unmapping what we mapped.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

impl Screen for Fb {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn capture(&mut self) -> (Vec<u8>, Geometry) {
        let g = self.geometry();
        let start = g.yoffset as usize * g.stride as usize;
        let len = (g.height as usize * g.stride as usize).min(self.len - start);
        let raw = self.mem()[start..start + len].to_vec();
        (raw, Geometry { yoffset: 0, ..g })
    }

    // Our drawing and restoring use the first page (pan 0), which is what xochitl shows.
    fn read_rect(&mut self, r: Rect) -> Vec<u8> {
        let mut out = Vec::with_capacity(r.area() * 2);
        for y in r.y..r.y + r.h {
            let s = self.offset(r.x, y);
            out.extend_from_slice(&self.mem()[s..s + r.w as usize * 2]);
        }
        out
    }

    fn write_rect(&mut self, r: Rect, data: &[u8]) {
        let n = r.w as usize * 2;
        for (i, y) in (r.y..r.y + r.h).enumerate() {
            let s = self.offset(r.x, y);
            self.mem_mut()[s..s + n].copy_from_slice(&data[i * n..(i + 1) * n]);
        }
    }

    fn refresh(&mut self, r: Rect, full: bool) {
        if let Err(e) = self.send_update(r, full) {
            eprintln!("refresh failed: {e}");
        }
    }

    fn refresh_fast(&mut self, r: Rect) {
        if let Err(e) = self.send_update_wave(r, false, WAVEFORM_A2) {
            eprintln!("refresh failed: {e}");
        }
    }
}

// --- input --------------------------------------------------------------------------------

/// IN-1: map device names to /dev/input/eventN from /proc/bus/input/devices.
pub fn parse_input_devices(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let name = block.lines().find_map(|l| l.strip_prefix("N: Name=")).map(|n| n.trim_matches('"').to_string());
        let ev = block
            .lines()
            .find_map(|l| l.strip_prefix("H: Handlers="))
            .and_then(|h| h.split_whitespace().find(|t| t.starts_with("event")).map(str::to_string));
        if let (Some(n), Some(e)) = (name, ev) {
            out.push((n, format!("/dev/input/{e}")));
        }
    }
    out
}

pub fn find_device(name_part: &str) -> std::io::Result<String> {
    let text = std::fs::read_to_string("/proc/bus/input/devices")?;
    parse_input_devices(&text)
        .into_iter()
        .find(|(n, _)| n.contains(name_part))
        .map(|(_, p)| p)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, format!("no input device named {name_part:?}")))
}

/// Size of `struct input_event`: two `long`s (time) + u16 + u16 + i32.
const EVENT_SIZE: usize = 2 * std::mem::size_of::<libc::c_long>() + 8;

pub struct EvDev {
    file: File,
}

impl EvDev {
    pub fn open(path: &str) -> std::io::Result<EvDev> {
        Ok(EvDev { file: File::open(path)? })
    }

    /// A second handle on the same open file (shares the grab).
    pub fn try_clone(&self) -> std::io::Result<EvDev> {
        Ok(EvDev { file: self.file.try_clone()? })
    }

    /// Blocking read of the next batch of events: (type, code, value).
    pub fn read(&mut self) -> std::io::Result<Vec<(u16, u16, i32)>> {
        let mut buf = [0u8; EVENT_SIZE * 64];
        let n = self.file.read(&mut buf)?;
        let tail = EVENT_SIZE - 8;
        Ok(buf[..n - n % EVENT_SIZE]
            .chunks_exact(EVENT_SIZE)
            .map(|e| {
                let t = u16::from_ne_bytes([e[tail], e[tail + 1]]);
                let c = u16::from_ne_bytes([e[tail + 2], e[tail + 3]]);
                let v = i32::from_ne_bytes(e[tail + 4..tail + 8].try_into().unwrap());
                (t, c, v)
            })
            .collect())
    }

    /// IN-11: tell xochitl the reader is active: the pen comes into range and leaves at once
    /// (BTN_TOOL_PEN 1, then 0; no position, nothing drawn). xochitl's sleep timer counts this
    /// as activity (measured 2026-12-09; a lone ABS_DISTANCE change doesn't count). Written
    /// through a second handle on the same device, so every reader gets it; the caller lets go
    /// of the grab around it, or only the grabbing handle would.
    pub fn inject_pen_presence(&self) -> std::io::Result<()> {
        use std::io::Write;
        const EV_SYN: u16 = 0;
        const EV_KEY: u16 = 1;
        const BTN_TOOL_PEN: u16 = 0x140;
        let ev = |t: u16, c: u16, v: i32| {
            let mut e = vec![0u8; EVENT_SIZE];
            let tail = EVENT_SIZE - 8;
            e[tail..tail + 2].copy_from_slice(&t.to_ne_bytes());
            e[tail + 2..tail + 4].copy_from_slice(&c.to_ne_bytes());
            e[tail + 4..].copy_from_slice(&v.to_ne_bytes());
            e
        };
        let mut w = OpenOptions::new().write(true).open(format!("/proc/self/fd/{}", self.file.as_raw_fd()))?;
        let mut buf = ev(EV_KEY, BTN_TOOL_PEN, 1);
        buf.extend(ev(EV_SYN, 0, 0));
        buf.extend(ev(EV_KEY, BTN_TOOL_PEN, 0));
        buf.extend(ev(EV_SYN, 0, 0));
        w.write_all(&buf)
    }

    /// IN-7: exclusive access while the panel is up.
    pub fn grab(&self, on: bool) -> std::io::Result<()> {
        // EVIOCGRAB takes the int by value.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), EVIOCGRAB as libc::Ioctl, on as libc::c_int) };
        if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Maximum of an absolute axis (touch ranges, IN-4).
    pub fn abs_max(&self, code: u16) -> std::io::Result<i32> {
        let mut info = [0i32; 6]; // value, minimum, maximum, fuzz, flat, resolution
        ioctl(self.file.as_raw_fd(), EVIOCGABS_BASE + code as u64, info.as_mut_ptr().cast())?;
        Ok(info[2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in1_parse_proc_bus_input_devices() {
        let text = include_str!("../tests/fixtures/proc_bus_input_devices.txt");
        let devs = parse_input_devices(text);
        let find = |n: &str| devs.iter().find(|(name, _)| name.contains(n)).map(|(_, p)| p.as_str());
        assert_eq!(find("Wacom"), Some("/dev/input/event0"));
        assert_eq!(find("gpio-keys"), Some("/dev/input/event1"));
        assert_eq!(find("cyttsp5_mt"), Some("/dev/input/event2"));
    }

    #[test]
    fn mxcfb_struct_is_72_bytes() {
        assert_eq!(std::mem::size_of::<MxcfbUpdateData>(), 72);
    }
}
