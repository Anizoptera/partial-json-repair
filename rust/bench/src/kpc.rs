//! Branch counters on Apple Silicon, read through the private `kperf`/`kperfdata` frameworks.
//!
//! Why: `proc_pid_rusage` gives instructions and cycles only, so a reader that trades
//! instructions for mispredicted branches (an action about every 3 bytes on model-style input)
//! showed its cost as cycles with no cause. These counters name it.
//!
//! Privilege split (maintainer ruling: one passwordless sudo rule for ONE root-owned helper):
//! choosing events and register layout (`kperfdata`) is userspace; switching the counters on
//! (`kpc_force_all_ctrs_set`, `kpc_set_config`, `kpc_set_counting`, `kpc_set_thread_counting`)
//! needs root and returns -1 without it. So `pjr-kpc enable` (a root-owned copy of the
//! `pjr-kpc` binary, never a user-writable file: a sudo rule on one would be root for anything)
//! does only that, and the unprivileged bench reads its own thread's counters around its loop.
//!
//! Every symbol is looked up at run time (`dlopen`), so a missing framework, an unknown event or
//! counters left off make `Reader::new` return `None` and the bench prints no branch column,
//! never a wrong one. Mechanism: Lemire's `counters` (`apple_arm_events.h`), itself from
//! ibireme's kpc demo; signatures there are reverse engineered.

use std::ffi::{CStr, c_char, c_int, c_void};

const KPERF: &CStr = c"/System/Library/PrivateFrameworks/kperf.framework/kperf";
const KPERFDATA: &CStr = c"/System/Library/PrivateFrameworks/kperfdata.framework/kperfdata";
/// Upper bound on hardware counter registers the kernel reports (`KPC_MAX_COUNTERS`).
const MAX: usize = 32;

/// The events read, each with the names different Apple core generations give it (the first
/// found wins). Order fixes the index in [`Reader::read`]'s result.
const EVENTS: [&[&CStr]; 4] = [
    &[c"FIXED_CYCLES", c"CPMU_CORE_CYCLE"],
    &[c"FIXED_INSTRUCTIONS"],
    &[c"INST_BRANCH"],
    &[c"BRANCH_MISPRED_NONSPEC", c"BRANCH_MISPREDICT"],
];
/// Index of each event in a [`Reader::read`] result.
pub const CYCLES: usize = 0;
pub const INSTRUCTIONS: usize = 1;
pub const BRANCHES: usize = 2;
pub const MISPREDICTS: usize = 3;

type Db = c_void;
type Event = c_void;
type Config = c_void;

struct Api {
    db_create: unsafe extern "C" fn(*const c_char, *mut *mut Db) -> c_int,
    db_event: unsafe extern "C" fn(*mut Db, *const c_char, *mut *mut Event) -> c_int,
    config_create: unsafe extern "C" fn(*mut Db, *mut *mut Config) -> c_int,
    config_force_counters: unsafe extern "C" fn(*mut Config) -> c_int,
    config_add_event: unsafe extern "C" fn(*mut Config, *mut *mut Event, u32, *mut u32) -> c_int,
    config_kpc_classes: unsafe extern "C" fn(*mut Config, *mut u32) -> c_int,
    config_kpc_count: unsafe extern "C" fn(*mut Config, *mut usize) -> c_int,
    config_kpc_map: unsafe extern "C" fn(*mut Config, *mut usize, usize) -> c_int,
    config_kpc: unsafe extern "C" fn(*mut Config, *mut u64, usize) -> c_int,
    force_all_ctrs_set: unsafe extern "C" fn(c_int) -> c_int,
    set_config: unsafe extern "C" fn(u32, *mut u64) -> c_int,
    set_counting: unsafe extern "C" fn(u32) -> c_int,
    set_thread_counting: unsafe extern "C" fn(u32) -> c_int,
    get_thread_counters: unsafe extern "C" fn(u32, u32, *mut u64) -> c_int,
}

fn symbol(library: *mut c_void, name: &CStr) -> Option<*mut c_void> {
    // SAFETY: `library` came from a successful `dlopen`; `name` is a NUL-terminated string.
    let found = unsafe { libc::dlsym(library, name.as_ptr()) };
    (!found.is_null()).then_some(found)
}

impl Api {
    #[expect(
        clippy::missing_transmute_annotations,
        reason = "each transmute's target is the declared type of the field it fills; repeating \
                  those signatures at every call would be a second copy that can drift"
    )]
    fn load() -> Option<Self> {
        // SAFETY: both paths are NUL-terminated; a failed load returns null, checked below.
        let (kperf, data) = unsafe {
            (
                libc::dlopen(KPERF.as_ptr(), libc::RTLD_LAZY),
                libc::dlopen(KPERFDATA.as_ptr(), libc::RTLD_LAZY),
            )
        };
        if kperf.is_null() || data.is_null() {
            return None;
        }
        macro_rules! f {
            ($lib:expr, $name:literal) => {
                // SAFETY: the symbol has the signature of the field it fills, as reverse
                // engineered in `apple_arm_events.h`; a missing symbol makes `load` fail.
                unsafe { core::mem::transmute::<*mut c_void, _>(symbol($lib, $name)?) }
            };
        }
        Some(Self {
            db_create: f!(data, c"kpep_db_create"),
            db_event: f!(data, c"kpep_db_event"),
            config_create: f!(data, c"kpep_config_create"),
            config_force_counters: f!(data, c"kpep_config_force_counters"),
            config_add_event: f!(data, c"kpep_config_add_event"),
            config_kpc_classes: f!(data, c"kpep_config_kpc_classes"),
            config_kpc_count: f!(data, c"kpep_config_kpc_count"),
            config_kpc_map: f!(data, c"kpep_config_kpc_map"),
            config_kpc: f!(data, c"kpep_config_kpc"),
            force_all_ctrs_set: f!(kperf, c"kpc_force_all_ctrs_set"),
            set_config: f!(kperf, c"kpc_set_config"),
            set_counting: f!(kperf, c"kpc_set_counting"),
            set_thread_counting: f!(kperf, c"kpc_set_thread_counting"),
            get_thread_counters: f!(kperf, c"kpc_get_thread_counters"),
        })
    }
}

/// The counter configuration for [`EVENTS`]: which kpc classes to enable, the register values,
/// and which counter register holds each event. Pure userspace (the event database), so the
/// root helper and the unprivileged reader derive the same layout independently.
struct Layout {
    classes: u32,
    regs: [u64; MAX],
    map: [usize; MAX],
}

fn layout(api: &Api) -> Result<Layout, String> {
    let mut db = core::ptr::null_mut();
    let mut config = core::ptr::null_mut();
    // SAFETY: every out-pointer below points at a local that outlives the call; the database and
    // config handles are only passed back to the library that made them.
    unsafe {
        if (api.db_create)(core::ptr::null(), &raw mut db) != 0 {
            return Err("kpep_db_create failed (no event database for this CPU)".into());
        }
        if (api.config_create)(db, &raw mut config) != 0 || (api.config_force_counters)(config) != 0
        {
            return Err("kpep_config_create failed".into());
        }
        for names in EVENTS {
            let mut event = core::ptr::null_mut();
            let found = names
                .iter()
                .any(|name| (api.db_event)(db, name.as_ptr(), &raw mut event) == 0);
            if !found {
                return Err(format!("no event among {names:?} on this CPU"));
            }
            if (api.config_add_event)(config, &raw mut event, 0, core::ptr::null_mut()) != 0 {
                return Err(format!("kpep_config_add_event failed for {names:?}"));
            }
        }
        let mut layout = Layout {
            classes: 0,
            regs: [0; MAX],
            map: [0; MAX],
        };
        let mut count = 0usize;
        if (api.config_kpc_classes)(config, &raw mut layout.classes) != 0
            || (api.config_kpc_count)(config, &raw mut count) != 0
            || (api.config_kpc_map)(config, layout.map.as_mut_ptr(), size_of_val(&layout.map)) != 0
            || (api.config_kpc)(config, layout.regs.as_mut_ptr(), size_of_val(&layout.regs)) != 0
        {
            return Err("kpep_config_kpc* failed".into());
        }
        Ok(layout)
    }
}

/// Switches the counters on for every thread (root only). Leaves them on until [`disable`].
pub fn enable() -> Result<(), String> {
    let api = Api::load().ok_or("kperf/kperfdata frameworks not loadable")?;
    let mut layout = layout(&api)?;
    // SAFETY: `regs` holds the register values the event database produced for these classes.
    let codes = unsafe {
        [
            (api.force_all_ctrs_set)(1),
            (api.set_config)(layout.classes, layout.regs.as_mut_ptr()),
            (api.set_counting)(layout.classes),
            (api.set_thread_counting)(layout.classes),
        ]
    };
    if codes.iter().any(|&code| code != 0) {
        return Err(format!(
            "kpc setters returned {codes:?} (force, config, counting, thread counting): run as root"
        ));
    }
    Ok(())
}

/// Switches the counters off and releases them to the system (root only).
pub fn disable() -> Result<(), String> {
    let api = Api::load().ok_or("kperf/kperfdata frameworks not loadable")?;
    // SAFETY: plain integer arguments.
    let codes = unsafe {
        [
            (api.set_thread_counting)(0),
            (api.set_counting)(0),
            (api.force_all_ctrs_set)(0),
        ]
    };
    if codes.iter().any(|&code| code != 0) {
        return Err(format!("kpc setters returned {codes:?}: run as root"));
    }
    Ok(())
}

/// Reads this thread's counters for [`EVENTS`]; built once per process.
pub struct Reader {
    api: Api,
    map: [usize; MAX],
}

impl Reader {
    /// `None` when the frameworks, the events or the counters are unavailable, including when
    /// `pjr-kpc enable` has not run: a read that fails here would fail at every row.
    pub fn new() -> Option<Self> {
        let api = Api::load()?;
        let map = layout(&api).ok()?.map;
        let reader = Self { api, map };
        reader.read().is_some().then_some(reader)
    }

    /// Cumulative counts for this thread, indexed by [`CYCLES`], [`INSTRUCTIONS`], [`BRANCHES`]
    /// and [`MISPREDICTS`].
    pub fn read(&self) -> Option<[u64; EVENTS.len()]> {
        let mut raw = [0u64; MAX];
        // SAFETY: `raw` holds `MAX` counters, the count passed; thread 0 is the calling thread.
        let code = unsafe { (self.api.get_thread_counters)(0, MAX as u32, raw.as_mut_ptr()) };
        if code != 0 {
            return None;
        }
        Some(core::array::from_fn(|k| raw[self.map[k]]))
    }
}
