//! Starting NVIDIA's DLSS library takes 1.5 to 2 seconds, on the main thread and before the game loads anything. The
//! result is first needed when DLSS is used or its settings change, so this starts it on another thread.

use core::{ffi::c_void, mem, ptr};
use std::{
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Instant,
};

use crate::patch::{self, Redirect};

/// `void (Renderer*)`: starts DLSS and stores whether it is available.
type Start = unsafe extern "system" fn(*mut c_void);
/// `void (Renderer*, int width, int height)`: stores which quality modes fit a window.
type Modes = unsafe extern "system" fn(*mut c_void, i32, i32);
/// Any of the functions that use the result. They have at most 5 arguments, none of them a float.
type Use = unsafe extern "system" fn(usize, usize, usize, usize, usize) -> usize;

const START: usize = 0x40b_d270;
const MODES: usize = 0x40c_d900;
const RESOLUTION: usize = 0x40c_dc30;
const CREATE: usize = 0x40b_d430;

const START_CALL: usize = 0x407_1b12;
/// Right after the start, for the first window.
const FIRST_MODES_CALL: usize = 0x3ac_74ed;
/// When the window changes.
const MODES_CALLS: [usize; 2] = [0x3ac_7e72, 0x58_566e];
const RESOLUTION_CALLS: [usize; 2] = [0x407_0230, 0x407_6a90];
const CREATE_CALL: usize = 0x3ef_3d80;
/// Global pointer to the graphics settings, and the upscaler and the anti-aliasing in them. 3 is DLSS and DLAA.
const SETTINGS: usize = 0x604_ba50;
const UPSCALER: usize = 0x77;
const ANTI_ALIASING: usize = 0x80;
const NVIDIA: u8 = 3;

static BASE: AtomicUsize = AtomicUsize::new(0);
static WORK: Work = Work::new();

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    BASE.store(base, Ordering::Relaxed);
    let call = |at: usize, expected: usize, replacement: usize| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(expected),
        replacement,
    };
    let modes_later = modes as *const () as usize;
    let calls = [
        call(START_CALL, START, start as *const () as usize),
        call(FIRST_MODES_CALL, MODES, first_modes as *const () as usize),
        call(MODES_CALLS[0], MODES, modes_later),
        call(MODES_CALLS[1], MODES, modes_later),
        call(RESOLUTION_CALLS[0], RESOLUTION, resolution as *const () as usize),
        call(RESOLUTION_CALLS[1], RESOLUTION, resolution as *const () as usize),
        call(CREATE_CALL, CREATE, create as *const () as usize),
    ];
    // SAFETY: same signatures (caller for the rest).
    unsafe { patch::redirect(&calls) }
}

/// Jobs that run in order on their own thread.
struct Work {
    state: Mutex<State>,
    idle: Condvar,
}

struct State {
    running: bool,
    jobs: Vec<Job>,
}

type Job = Box<dyn FnOnce() + Send>;

impl Work {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                running: false,
                jobs: Vec::new(),
            }),
            idle: Condvar::new(),
        }
    }

    /// Runs a job on the thread, started if needed, or here if there is none to be had.
    fn begin(&'static self, job: Job) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.jobs.push(job);
            if mem::replace(&mut state.running, true) {
                return;
            }
        }
        if thread::Builder::new().spawn(|| self.run()).is_err() {
            self.run();
        }
    }

    fn run(&self) {
        loop {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.jobs.is_empty() {
                state.running = false;
                self.idle.notify_all();
                return;
            }
            let job = state.jobs.remove(0);
            drop(state);
            job();
        }
    }

    /// Runs a job after those of the thread, without waiting for it, or here if the thread is done.
    fn after(&self, job: Job) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.running {
            state.jobs.push(job);
        } else {
            drop(state);
            job();
        }
    }

    /// Waits until the thread is done. Returns whether it was not.
    fn wait(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = state.running;
        drop(
            self.idle
                .wait_while(state, |state| state.running)
                .unwrap_or_else(PoisonError::into_inner),
        );
        waited
    }
}

fn game(function: usize) -> usize {
    BASE.load(Ordering::Relaxed).wrapping_add(function)
}

/// Whether DLSS or DLAA is selected, or the settings are not there yet. If DLSS is not ready when the game checks these
/// settings, it switches them off and saves that.
fn needed_now() -> bool {
    // SAFETY: the global of the supported build. The game reads the same fields soon after, on this thread.
    unsafe {
        let settings = ptr::read(game(SETTINGS) as *const usize);
        settings == 0
            || [UPSCALER, ANTI_ALIASING]
                .iter()
                .any(|&field| ptr::read(settings.wrapping_add(field) as *const u8) == NVIDIA)
    }
}

unsafe extern "system" fn start(renderer: *mut c_void) {
    if needed_now() {
        crate::log(format_args!("dlss: in use, started as usual"));
        // SAFETY: the game's own call.
        return unsafe { mem::transmute::<usize, Start>(game(START))(renderer) };
    }
    let renderer = renderer as usize;
    WORK.begin(Box::new(move || {
        let started = Instant::now();
        // SAFETY: the game's own call. The renderer lives until the game exits, and its Direct3D device may be used by
        // several threads.
        unsafe { mem::transmute::<usize, Start>(game(START))(renderer as *mut c_void) };
        crate::log(format_args!("dlss: started in {} ms", started.elapsed().as_millis()));
    }));
}

unsafe extern "system" fn first_modes(renderer: *mut c_void, width: i32, height: i32) {
    let renderer = renderer as usize;
    WORK.after(Box::new(move || {
        // SAFETY: as in `start`.
        unsafe { mem::transmute::<usize, Modes>(game(MODES))(renderer as *mut c_void, width, height) };
    }));
}

unsafe extern "system" fn modes(renderer: *mut c_void, width: i32, height: i32) {
    wait("a new window size");
    // SAFETY: the game's own call.
    unsafe { mem::transmute::<usize, Modes>(game(MODES))(renderer, width, height) }
}

unsafe extern "system" fn resolution(this: usize, mode: usize, third: usize, fourth: usize, fifth: usize) -> usize {
    wait("the resolution");
    // SAFETY: the game's own call.
    unsafe { mem::transmute::<usize, Use>(game(RESOLUTION))(this, mode, third, fourth, fifth) }
}

unsafe extern "system" fn create(this: usize, mode: usize, third: usize, fourth: usize, fifth: usize) -> usize {
    wait("DLSS itself");
    // SAFETY: the game's own call.
    unsafe { mem::transmute::<usize, Use>(game(CREATE))(this, mode, third, fourth, fifth) }
}

fn wait(reason: &str) {
    let started = Instant::now();
    if WORK.wait() {
        crate::log(format_args!(
            "dlss: {reason} waited {} ms",
            started.elapsed().as_millis()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn keeps_the_order_and_waits() {
        static TEST: Work = Work::new();
        let (send, receive) = mpsc::channel();
        assert!(!TEST.wait(), "nothing to wait for yet");
        let first = send.clone();
        TEST.begin(Box::new(move || {
            thread::sleep(Duration::from_millis(50));
            first.send(1).unwrap();
        }));
        let second = send.clone();
        TEST.after(Box::new(move || second.send(2).unwrap()));
        assert!(receive.try_recv().is_err(), "must not run here");
        assert!(TEST.wait());
        assert_eq!(receive.try_iter().collect::<Vec<_>>(), [1, 2]);
        TEST.after(Box::new(move || send.send(3).unwrap()));
        assert_eq!(receive.try_recv(), Ok(3), "runs at once when the thread is done");
        assert!(!TEST.wait());
    }
}
