//! The game loads its data (the module) in steps and starts a step only when all jobs of the one before are done:
//!
//! * 0: localization and sound
//! * 1: data banks
//! * 2: content, templates and stats
//! * 3 and later: whatever needs all of that
//!
//! Most of this can run at the same time. What cannot:
//!
//! * Stats are read as text first. Their formulas are parsed after that, and look up action resources and difficulty
//!   classes in the data banks by name. They never look at the two slowest banks, `Flags/` and one more.
//! * After the stats, scripts of mods change data banks and templates.
//! * Triggers among the templates look up their tags in that data bank.
//!
//! One long job of step 3 only reads the descriptions of recorded voices, for which it needs the language and the list
//! of mods. It runs right after localization. Another loads the icon atlases, for which it needs the textures in the content.
//! It runs right after that. The normal game loads them after the scripts of mods, so scripts need not wait for it
//! (`atlas_overlap`).
//!
//! Step 1 also tells the sound system that it is ready, which then prepares common sounds: music of the main menu,
//! weapons, footsteps. If the job for sound is not done, their sound banks are missing and they stay silent. So step 1
//! waits for that job.
//!
//! So the stats job waits in two places, and templates wait for the tags. Of about 130 banks, tags are loaded first, and
//! the slowest right after. Step 2 starts before step 1: a worker that waits for smaller jobs takes
//! any other job meanwhile, and with many jobs queued, content, templates and stats end up on one worker, one after
//! the other. For the same reason the first of the three jobs that a worker takes runs the stats, whichever it is, and
//! no bank may start before these three have: they could then run inside the bank's job and wait for it forever.

use core::{cell::Cell, mem, ptr, slice};
use std::sync::{
    Condvar, Mutex, MutexGuard, OnceLock, PoisonError,
    atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
};

use crate::{
    game::{self, Build},
    patch::{self, Redirect, Splice},
};

/// `mov eax, [r13+18h]` (unfinished jobs); `movsxd rdx, [r12+20h]` (step). A step runs if `eax` is 0.
const CHECK_CODE: [u8; 9] = [0x41, 0x8b, 0x45, 0x18, 0x49, 0x63, 0x54, 0x24, 0x20];
/// In the loader (`r13`): list of banks, and the length in that.
const UNFINISHED: usize = 0x18;
const BANK_LIST: usize = 0x30;
const BANK_COUNT: usize = 0x2c;
const BANKS: usize = 0x30;
/// Stats, templates and maybe localization block a worker while others have to go on. The game has 3 fewer than this.
const CPUS: usize = 8;

/// From the loader to the module, and the list of mods in that.
const MODULE: [usize; 2] = [0x10, 0x140];
const MODS: usize = 0x158;

/// The job of one bank: `push rbx; sub rsp, 20h; mov rbx, rcx`.
const BANK_JOB_CODE: [u8; 9] = [0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0xd9];
/// The other jobs: `add rcx, 18h; jmp`, before the 4 bytes that say where to.
const OTHER_JOB_CODE: [u8; 5] = [0x48, 0x83, 0xc1, 0x18, 0xe9];

const STEP_LOCALIZATION: i32 = 0;
const STEP_BANKS: i32 = 1;
const STEP_STATS: i32 = 2;
const STEP_AFTER: i32 = 3;

/// `(job data or manager, ...)`; nothing here looks at the arguments.
type Function = unsafe extern "system" fn(usize, usize, usize) -> usize;

/// The last call of the sound job: `(manager, object, name, _, seconds, _, _)`
type PlayEvent = unsafe extern "system" fn(usize, usize, usize, usize, f32, usize, usize) -> usize;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ADDRS: OnceLock<&'static game::Module> = OnceLock::new();
static LOADER: AtomicUsize = AtomicUsize::new(0);
static PROGRESS: Mutex<Progress> = Mutex::new(Progress::new());
static CHANGED: Condvar = Condvar::new();
static ATLAS_OVERLAP: AtomicBool = AtomicBool::new(false);

fn addrs() -> &'static game::Module {
    ADDRS.get().copied().unwrap_or(&game::DX11.module)
}

thread_local! {
    /// The jobs this thread is in, to never wait for one of them.
    static INSIDE: Cell<Inside> = const { Cell::new(Inside { localization: false, sound: false, other: false }) };
}

#[derive(Clone, Copy)]
struct Inside {
    localization: bool,
    sound: bool,
    /// Content or templates.
    other: bool,
}

/// Jobs queued and finished, since the game started: it can load a module more than once.
#[derive(Clone, Copy, Default)]
struct Jobs {
    queued: usize,
    done: usize,
}

impl Jobs {
    const fn new() -> Self {
        Self { queued: 0, done: 0 }
    }

    const fn all_done(self) -> bool {
        self.done >= self.queued
    }
}

struct Progress {
    localization: Jobs,
    sound: Jobs,
    banks: Jobs,
    /// Those of them in `SLOW`.
    slow: Jobs,
    /// Banks to load, the next one last.
    waiting: Vec<usize>,
    /// `done` counts the times the tags were loaded.
    tags: Jobs,
    /// Content and templates.
    other: Jobs,
    /// `done` counts started ones.
    stats: Jobs,
    /// How many of the three jobs of step 2 a worker has taken.
    taken: usize,
    /// Voices read early and not asked for yet.
    voices: bool,
    /// The same for icon atlases.
    atlases: bool,
    order: usize,
}

impl Progress {
    const fn new() -> Self {
        Self {
            localization: Jobs::new(),
            sound: Jobs::new(),
            banks: Jobs::new(),
            slow: Jobs::new(),
            waiting: Vec::new(),
            tags: Jobs::new(),
            other: Jobs::new(),
            stats: Jobs::new(),
            taken: 0,
            voices: false,
            atlases: false,
            order: 0,
        }
    }

    /// Whether all banks but the slow ones are loaded.
    const fn formula_banks_done(&self) -> bool {
        self.banks.done.wrapping_sub(self.slow.done) >= self.banks.queued.wrapping_sub(self.slow.queued)
    }

    /// The step to run now instead of `step`, or `None` to wait. `jobs`: how many are not done yet.
    ///
    /// Each step sets the next number when it starts, so what follows the two swapped steps is corrected here as well.
    fn next(&mut self, step: i32, jobs: u32) -> Option<i32> {
        match (self.order, step) {
            (0, STEP_BANKS) => {
                self.order = 1;
                self.other.queued = self.other.queued.wrapping_add(2);
                self.stats.queued = self.stats.queued.wrapping_add(1);
                self.taken = 0;
                self.tags.queued = self.tags.queued.wrapping_add(1);
                Some(STEP_STATS)
            }
            (1, STEP_AFTER) if self.taken >= 3 && self.sound.all_done() => {
                self.order = 2;
                Some(STEP_BANKS)
            }
            (2, STEP_STATS) if jobs == 0 => {
                self.order = 0;
                Some(STEP_AFTER)
            }
            (0, _) if jobs == 0 => {
                if step == STEP_LOCALIZATION {
                    self.localization.queued = self.localization.queued.wrapping_add(1);
                    self.sound.queued = self.sound.queued.wrapping_add(1);
                }
                Some(step)
            }
            _ => None,
        }
    }
}

fn progress() -> MutexGuard<'static, Progress> {
    PROGRESS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wait(ready: impl Fn(&Progress) -> bool) {
    let waited = CHANGED.wait_while(progress(), |progress| !ready(progress));
    drop(waited.unwrap_or_else(PoisonError::into_inner));
}

fn change(edit: impl FnOnce(&mut Progress)) {
    edit(&mut progress());
    CHANGED.notify_all();
}

/// Replaces a whole job, so nothing after the replaced instructions runs. A jump leaves no frame without unwind data.
fn job(at: usize, expected: &[u8], function: Function) -> Splice<'_> {
    let mut code = Vec::new();
    patch::jump(&mut code, function as usize);
    Splice { at, expected, code }
}

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &'static Build, atlas_overlap: bool) -> Result<(), patch::Error> {
    if std::thread::available_parallelism().map_or(1, usize::from) < CPUS {
        return Err(patch::Error::TooFewCpus);
    }
    // The game's own option for fewer workers. Too few of them would wait for each other.
    if std::env::args_os().any(|argument| argument.to_string_lossy().to_lowercase().contains("cpulimit")) {
        return Err(patch::Error::TooFewCpus);
    }
    BASE.store(base, Ordering::Relaxed);
    ATLAS_OVERLAP.store(atlas_overlap, Ordering::Relaxed);
    let _ = ADDRS.set(&build.module);
    let m = &build.module;
    let calls = [
        (m.localization, localization as Function),
        (m.sound, sound),
        (m.last_bank, last_bank),
        (m.content, content),
        (m.formulas, formulas),
        (m.stats_end, stats_end),
        (m.voices, voices),
        (m.atlases, atlases),
    ]
    .map(|((at, function), replacement)| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(function),
        replacement: replacement as usize,
    });

    let calls = [
        calls.as_slice(),
        &[Redirect {
            at: base.wrapping_add(m.sound_end.0),
            expected: base.wrapping_add(m.sound_end.1),
            replacement: sound_end as PlayEvent as usize,
        }],
    ]
    .concat();

    let mut check = vec![0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53]; // push r8, r9, r10, r11
    check.extend([0x48, 0x83, 0xec, 0x20]); // sub rsp, 20h: the stack is aligned here
    check.extend([0x49, 0x8b, 0xcd]); // mov rcx, r13
    check.extend([0x49, 0x8d, 0x54, 0x24, 0x20]); // lea rdx, [r12+20h]
    patch::call(
        &mut check,
        step as unsafe extern "system" fn(usize, *mut i32) -> u32 as usize,
    );
    check.extend([0x48, 0x83, 0xc4, 0x20]); // add rsp, 20h
    check.extend([0x41, 0x5b, 0x41, 0x5a, 0x41, 0x59, 0x41, 0x58]); // pop r11, r10, r9, r8
    check.extend([0x49, 0x63, 0x54, 0x24, 0x20]); // movsxd rdx, [r12+20h]

    let other = |at: usize, to: usize| patch::with_target(OTHER_JOB_CODE, base.wrapping_add(at), base.wrapping_add(to));
    let templates_code = other(m.templates_job, m.templates);
    let stats_code = other(m.stats_job, m.stats);

    // SAFETY: the redirected functions keep their signatures, and the new code does what it replaces. The functions
    // need the loader that `step` stores, so all of this is installed or nothing.
    unsafe {
        patch::both(
            &calls,
            &[
                job(base.wrapping_add(m.bank_job), &BANK_JOB_CODE, bank),
                job(base.wrapping_add(m.templates_job), &templates_code, templates),
                job(base.wrapping_add(m.stats_job), &stats_code, stats),
                Splice {
                    at: base.wrapping_add(m.check),
                    expected: &CHECK_CODE,
                    code: check,
                },
            ],
        )
    }
}

/// Returns 0 if the step may run, and may change the step.
unsafe extern "system" fn step(loader: usize, step: *mut i32) -> u32 {
    let m = addrs();
    // SAFETY: the game's own fields. Only this thread changes the step, and the list of banks is complete.
    unsafe {
        let jobs = AtomicU32::from_ptr(loader.wrapping_add(UNFINISHED) as *mut u32).load(Ordering::SeqCst);
        LOADER.store(loader, Ordering::Relaxed);
        let now = ptr::read(step);
        let mut progress = progress();
        let next = progress.next(now, jobs);
        if next == Some(STEP_BANKS) {
            progress.waiting = banks(loader);
            // The last one is of another kind, with its own job.
            let count = progress.waiting.len().wrapping_add(1);
            progress.banks.queued = progress.banks.queued.wrapping_add(count);
            let slow = progress
                .waiting
                .iter()
                .filter(|&&bank| m.slow.contains(&kind(bank)))
                .count();
            progress.slow.queued = progress.slow.queued.wrapping_add(slow);
        }
        if let Some(next) = next {
            ptr::write(step, next);
            return 0;
        }
        jobs.max(1)
    }
}

/// The banks to load, the first one last.
///
/// # Safety
/// `loader` must be the game's loader.
unsafe fn banks(loader: usize) -> Vec<usize> {
    // SAFETY: the list does not change after the start of the game.
    let mut banks = unsafe {
        let list = ptr::read(loader.wrapping_add(BANK_LIST) as *const usize);
        let count = ptr::read(list.wrapping_add(BANK_COUNT) as *const u32) as usize;
        slice::from_raw_parts(ptr::read(list.wrapping_add(BANKS) as *const *const usize), count).to_vec()
    };
    banks.reverse();
    // SAFETY: the list holds banks.
    banks.sort_by_key(|&bank| importance(unsafe { kind(bank) }, addrs()));
    banks
}

fn importance(kind: usize, m: &game::Module) -> usize {
    if kind == m.tags {
        return 3;
    }
    m.slow
        .iter()
        .rev()
        .position(|&slow| slow == kind)
        .map_or(0, |index| index.wrapping_add(1))
}

/// The function table of a bank, as in the executable.
///
/// # Safety
/// `bank` must be a bank.
unsafe fn kind(bank: usize) -> usize {
    // SAFETY: objects start with the pointer to it.
    unsafe { ptr::read(bank as *const usize) }.wrapping_sub(BASE.load(Ordering::Relaxed))
}

/// The job of the game for one bank. Loads the most important one that is left.
unsafe extern "system" fn bank(_: usize, _: usize, _: usize) -> usize {
    let bank = progress().waiting.pop();
    if let Some(bank) = bank {
        // SAFETY: in a job for a bank, each of them once.
        unsafe { load_bank(bank) };
    }
    0
}

/// What the job of the game does.
///
/// # Safety
/// `bank` must be one the game queued a job for, and only once per job.
unsafe fn load_bank(bank: usize) {
    let loader = LOADER.load(Ordering::Relaxed);
    let m = addrs();
    // SAFETY: the second function of a bank loads it (caller for the rest).
    unsafe {
        let functions = ptr::read(bank as *const *const Function);
        ptr::read(functions.add(1))(bank, module(loader).wrapping_add(MODS), 0);
        let kind = kind(bank);
        change(|progress| {
            if kind == m.tags {
                progress.tags.done = progress.tags.queued;
            }
            if m.slow.contains(&kind) {
                progress.slow.done = progress.slow.done.wrapping_add(1);
            }
            progress.banks.done = progress.banks.done.wrapping_add(1);
        });
        AtomicU32::from_ptr(loader.wrapping_add(UNFINISHED) as *mut u32).fetch_sub(1, Ordering::SeqCst);
    }
}

/// # Safety
/// The arguments must be the game's own for the function at `at`.
unsafe fn original(at: usize, a: usize, b: usize, c: usize) -> usize {
    let function = BASE.load(Ordering::Relaxed).wrapping_add(at);
    // SAFETY: a function of the supported build (caller for the rest).
    unsafe { mem::transmute::<usize, Function>(function)(a, b, c) }
}

unsafe extern "system" fn localization(a: usize, b: usize, c: usize) -> usize {
    let m = addrs();
    let outer = INSIDE.get();
    INSIDE.set(Inside {
        localization: true,
        ..outer
    });
    // SAFETY: the game's own call.
    let result = unsafe { original(m.localization.1, a, b, c) };
    INSIDE.set(outer);
    change(|progress| progress.localization.done = progress.localization.done.wrapping_add(1));
    // Still in the job, so step 3 waits for this as well.
    // SAFETY: what the later job does, with the same arguments.
    unsafe {
        let voices = ptr::read(BASE.load(Ordering::Relaxed).wrapping_add(m.voices_pointer) as *const usize);
        original(
            m.voices.1,
            voices,
            module(LOADER.load(Ordering::Relaxed)).wrapping_add(MODS),
            0,
        );
    }
    progress().voices = true;
    result
}

/// Most of the sound job. `sound_end` follows in the same job.
unsafe extern "system" fn sound(a: usize, b: usize, c: usize) -> usize {
    let outer = INSIDE.get();
    INSIDE.set(Inside { sound: true, ..outer });
    // SAFETY: the game's own call.
    let result = unsafe { original(addrs().sound.1, a, b, c) };
    INSIDE.set(outer);
    result
}

unsafe extern "system" fn sound_end(
    manager: usize,
    object: usize,
    name: usize,
    kind: usize,
    seconds: f32,
    first: usize,
    second: usize,
) -> usize {
    let function = BASE.load(Ordering::Relaxed).wrapping_add(addrs().sound_end.1);
    // SAFETY: the game's own call.
    let result =
        unsafe { mem::transmute::<usize, PlayEvent>(function)(manager, object, name, kind, seconds, first, second) };
    change(|progress| progress.sound.done = progress.sound.queued);
    result
}

unsafe extern "system" fn voices(a: usize, b: usize, c: usize) -> usize {
    if mem::take(&mut progress().voices) {
        return 0;
    }
    // SAFETY: the game's own call.
    unsafe { original(addrs().voices.1, a, b, c) }
}

unsafe extern "system" fn atlases(a: usize, b: usize, c: usize) -> usize {
    if mem::take(&mut progress().atlases) {
        return 0;
    }
    // SAFETY: the game's own call.
    unsafe { original(addrs().atlases.1, a, b, c) }
}

unsafe extern "system" fn last_bank(a: usize, b: usize, c: usize) -> usize {
    // SAFETY: the game's own call.
    let result = unsafe { original(addrs().last_bank.1, a, b, c) };
    change(|progress| progress.banks.done = progress.banks.done.wrapping_add(1));
    result
}

/// The job of the game for content; it counts itself as finished afterwards. The other two do that inside.
unsafe extern "system" fn content(_: usize, _: usize, _: usize) -> usize {
    // SAFETY: called in a job of step 2.
    unsafe { step_2(true) }
}

unsafe extern "system" fn templates(_: usize, _: usize, _: usize) -> usize {
    // SAFETY: as above.
    unsafe { step_2(false) }
}

unsafe extern "system" fn stats(_: usize, _: usize, _: usize) -> usize {
    // SAFETY: as above.
    unsafe { step_2(false) }
}

/// Runs the most important part of step 2 that is left. `counted`: the caller counts a finished job.
///
/// # Safety
/// Only for the three jobs of step 2.
unsafe fn step_2(counted: bool) -> usize {
    let mut part = 0;
    change(|progress| {
        part = progress.taken;
        progress.taken = part.wrapping_add(1);
        if part == 0 {
            progress.stats.done = progress.stats.done.wrapping_add(1);
        }
    });
    let loader = LOADER.load(Ordering::Relaxed);
    let m = addrs();
    let outer = INSIDE.get();
    if outer.sound {
        // The sound job waits for this one, which may wait for step 1. Rather a few silent sounds than waiting forever.
        crate::log(format_args!("module_overlap: step 2 inside the sound job"));
        change(|progress| progress.sound.done = progress.sound.queued);
    }
    // SAFETY: the game's own calls: content gets the module, the others a pointer to the address of the loader, which
    // they need only during the call. Each part counts as finished exactly once, after it has run.
    unsafe {
        let unfinished = AtomicU32::from_ptr(loader.wrapping_add(UNFINISHED) as *mut u32);
        if part < 2 && counted {
            unfinished.fetch_add(1, Ordering::SeqCst);
        }
        if part == 0 {
            return original(m.stats, &raw const loader as usize, 0, 0);
        }
        INSIDE.set(Inside { other: true, ..outer });
        if part == 1 {
            wait(|progress| progress.tags.all_done());
            original(m.templates, &raw const loader as usize, 0, 0);
        } else {
            original(m.content.1, module(loader), 0, 0);
        }
        INSIDE.set(outer);
        let done = |progress: &mut Progress| progress.other.done = progress.other.done.wrapping_add(1);
        let overlap = ATLAS_OVERLAP.load(Ordering::Relaxed);
        if overlap {
            change(done);
        }
        if part >= 2 {
            // Still in the job, so step 3 waits for this as well.
            let manager = ptr::read(BASE.load(Ordering::Relaxed).wrapping_add(m.atlases_pointer) as *const usize);
            original(m.atlases.1, manager, module(loader), 0);
            progress().atlases = true;
        }
        if !overlap {
            change(done);
        }
        if part >= 2 && !counted {
            unfinished.fetch_sub(1, Ordering::SeqCst);
        }
    }
    0
}

/// # Safety
/// `loader` must be the game's loader.
unsafe fn module(loader: usize) -> usize {
    let [client, module] = MODULE;
    // SAFETY: both objects exist since the start of step 0.
    unsafe {
        let client = ptr::read(loader.wrapping_add(client) as *const usize);
        ptr::read(client.wrapping_add(module) as *const usize)
    }
}

unsafe extern "system" fn formulas(a: usize, b: usize, c: usize) -> usize {
    let m = addrs();
    let inside = INSIDE.get();
    wait(|progress| {
        // The banks are queued only after the stats job has started, maybe not yet.
        progress.order != 1
            && progress.formula_banks_done()
            && (inside.localization || progress.localization.all_done())
    });
    if inside.localization {
        crate::log(format_args!("module_overlap: stats inside the localization job"));
    }
    // SAFETY: the game's own call.
    let result = unsafe { original(m.formulas.1, a, b, c) };
    // Scripts of mods come next, and see everything.
    wait(|progress| progress.banks.all_done());
    result
}

unsafe extern "system" fn stats_end(a: usize, b: usize, c: usize) -> usize {
    if INSIDE.get().other {
        // The normal game has no guarantee here either.
        crate::log(format_args!(
            "module_overlap: stats inside the content or templates job"
        ));
    } else {
        wait(|progress| progress.other.all_done());
    }
    // SAFETY: the game's own call.
    unsafe { original(addrs().stats_end.1, a, b, c) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_every_step_once() {
        let mut progress = Progress::new();
        for round in 1..3 {
            let (mut step, mut ran) = (0, Vec::new());
            while step < 6 {
                // Steps after the swapped ones have to wait for all jobs, and the banks for the jobs of step 2.
                if matches!(ran.len(), 3..) || ran.is_empty() {
                    assert_eq!(progress.next(step, 1), None, "{ran:?}");
                }
                if ran.len() == 2 {
                    assert_eq!(progress.next(step, 0), None, "banks before step 2");
                    progress.taken = 3;
                    assert_eq!(progress.next(step, 0), None, "banks before sound");
                    progress.sound.done = round;
                }
                let jobs = u32::from(matches!(ran.len(), 1 | 2));
                let now = progress.next(step, jobs).unwrap();
                ran.push(now);
                step = now + 1; // what the game does
            }
            assert_eq!(ran, [0, 2, 1, 3, 4, 5]);
            assert_eq!(
                [
                    progress.localization.queued,
                    progress.sound.queued,
                    progress.stats.queued
                ],
                [round; 3]
            );
        }
    }

    #[test]
    fn tags_and_slow_banks_come_first() {
        let m = &game::DX11.module;
        let mut kinds = [5, m.slow[1], 6, m.tags, m.slow[0], 7];
        kinds.sort_by_key(|&kind| importance(kind, m));
        kinds.reverse();
        assert_eq!(kinds[..3], [m.tags, m.slow[0], m.slow[1]]);
    }
}
