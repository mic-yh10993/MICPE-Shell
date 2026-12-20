// SPDX-License-Identifier: GPL-3.0-or-later
//! Master volume through Core Audio (MMDevice + IAudioEndpointVolume), adapted from
//! plugins/topbar/src/status.rs (MIT OR Apache-2.0). No audio endpoint (a PE without
//! the audio stack) reads as None: the slider is drawn disabled, never an error.
#![allow(unsafe_op_in_unsafe_fn)]
use std::cell::{Cell, RefCell};
use windows::Win32::{
    Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender},
    System::Com::{CLSCTX_ALL, CoCreateInstance},
};

thread_local! {
    static EP: RefCell<Option<IAudioEndpointVolume>> = const { RefCell::new(None) };
    static VOL: Cell<Option<(i32, bool)>> = const { Cell::new(None) }; // (percent, muted)
}

unsafe fn endpoint() -> Option<IAudioEndpointVolume> {
    EP.with_borrow_mut(|e| {
        if e.is_none() {
            *e = (|| -> windows::core::Result<IAudioEndpointVolume> {
                let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                en.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
            })()
            .ok();
        }
        e.clone()
    })
}

/// Re-reads the endpoint; None when there is no audio device to control.
pub fn read() -> Option<(i32, bool)> {
    unsafe {
        let v = endpoint().and_then(|e| Some(((e.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as i32, e.GetMute().ok()?.as_bool())));
        if v.is_none() {
            EP.with_borrow_mut(|e| *e = None); // device changed: look the endpoint up again next time
        }
        VOL.set(v);
        v
    }
}

pub fn current() -> Option<(i32, bool)> {
    VOL.get()
}

pub fn set(v: i32) {
    set_fast(v);
    read();
}

/// v0.7.8: the slider-drag path. Sets the endpoint volume for real
/// (SetMasterVolumeLevelScalar) and updates the cached value
/// optimistically, without the read-back round trip per mouse-move
/// frame; the caller calls read() once when the drag ends to
/// confirm what the endpoint actually took.
pub fn set_fast(v: i32) {
    unsafe {
        if let Some(e) = endpoint() {
            let v = v.clamp(0, 100);
            let _ = e.SetMasterVolumeLevelScalar(v as f32 / 100.0, std::ptr::null());
            let _ = e.SetMute(false, std::ptr::null());
            VOL.set(Some((v, false)));
        }
    }
}

pub fn toggle_mute() {
    unsafe {
        if let Some(e) = endpoint() {
            let muted = VOL.get().is_some_and(|v| v.1);
            let _ = e.SetMute(!muted, std::ptr::null());
            read();
        }
    }
}
