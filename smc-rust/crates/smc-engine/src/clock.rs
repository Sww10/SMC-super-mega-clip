//! One clock for pictures and sound, in steps of 100 ns, and a timer that is exact enough for 60 a second.

use windows::core::Result;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, GetCurrentThread, SetThreadPriority, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, THREAD_PRIORITY_HIGHEST, TIMER_ALL_ACCESS,
};

use crate::mix::RATE;

pub const SECOND: i64 = 10_000_000;

pub fn now() -> i64 {
    let (mut count, mut a_second) = (0, 1);
    // SAFETY: both outlive the calls, which never fail on the Windows versions SMC runs on.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut a_second);
    }
    (i128::from(count) * i128::from(SECOND) / i128::from(a_second)) as i64
}

/// Time as a number of samples; before the beginning is 0.
pub fn samples(time: i64) -> u64 {
    (i128::from(time.max(0)) * i128::from(RATE) / i128::from(SECOND)) as u64
}

pub fn samples_since(from: i64) -> u64 {
    samples(now() - from)
}

/// This thread goes before the others: it works only for a moment, but that has to be in time.
pub fn hurry() {
    // SAFETY: plain call for the thread itself.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

pub struct Timer(HANDLE);

impl Timer {
    pub fn new() -> Result<Timer> {
        // SAFETY: plain call; the handle is closed in `drop`.
        unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.map(Timer)
    }

    pub fn wait_until(&self, at: i64) {
        let left = at - now();
        if left > 0 {
            // SAFETY: the time outlives the call; less than 0 means "from now on".
            unsafe {
                if SetWaitableTimer(self.0, &-left, 0, None, None, false).is_ok() {
                    WaitForSingleObject(self.0, 1000);
                }
            }
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        // SAFETY: made in `new`, used nowhere else.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
