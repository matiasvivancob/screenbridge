//! Hardware decode (VAAPI through libavcodec, see decode.c).

use std::ffi::{CStr, c_char, c_int};

#[repr(C)]
pub struct Picture {
    pub y: *const u8,
    pub uv: *const u8,
    pub ypitch: c_int,
    pub uvpitch: c_int,
    pub w: c_int,
    pub h: c_int,
    frame: *mut u8,
}
unsafe impl Send for Picture {} // owns its frame; nothing else references it

impl Drop for Picture {
    fn drop(&mut self) {
        unsafe { sb_pic_free(self) }
    }
}

enum Dec {}
unsafe extern "C" {
    fn sb_open(name: *const c_char, err: *mut c_int) -> *mut Dec;
    fn sb_close(d: *mut Dec);
    fn sb_decode(d: *mut Dec, data: *const u8, n: c_int, out: *mut Picture) -> c_int;
    fn sb_pic_free(p: *mut Picture);
    fn sb_error(err: c_int, buf: *mut c_char, n: c_int);
}

fn message(err: c_int) -> String {
    let mut b = [0 as c_char; 128];
    unsafe {
        sb_error(err, b.as_mut_ptr(), b.len() as c_int);
        CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned()
    }
}

pub struct Decoder {
    d: *mut Dec,
    /// Codec id as in the packet header: 0 H.264, 1 HEVC, 2 AV1, 3 VP9.
    pub codec: u8,
}

impl Decoder {
    pub fn new(codec: u8) -> Result<Self, String> {
        let name = match codec {
            1 => c"hevc",
            2 => c"av1",
            3 => c"vp9",
            _ => c"h264",
        };
        let mut err = 0;
        let d = unsafe { sb_open(name.as_ptr(), &mut err) };
        if d.is_null() { Err(message(err)) } else { Ok(Decoder { d, codec }) }
    }

    /// One complete access unit in, newest decoded picture out.
    pub fn decode(&mut self, au: &[u8]) -> Result<Option<Picture>, String> {
        let mut p = std::mem::MaybeUninit::uninit();
        match unsafe { sb_decode(self.d, au.as_ptr(), au.len() as c_int, p.as_mut_ptr()) } {
            1 => Ok(Some(unsafe { p.assume_init() })),
            0 => Ok(None),
            e => Err(message(e)),
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { sb_close(self.d) }
    }
}
