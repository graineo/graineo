//! Platform facts and settings the computing needs on every system: thread priorities, the shared background pool,
//! processor cores and memory (available memory, memory pressure). Used by the library, the app and the engine; on
//! systems without them (browser) the answers fall back to neutral values.

/// Move this thread to the very back (macOS: QOS_CLASS_BACKGROUND, efficiency cores; Windows: background mode and
/// EcoQoS; Linux: nice 10 and idle disk priority).
pub fn background_priority() {
    set_priority(Priority::Background);
}

/// Priority classes of the app's threads (macOS: quality of service).
/// - `UserInitiated`: what the user is waiting for (opening, rendering, zooming, export on request).
/// - `Utility`: work for the near future that the user may soon need (preloading the neighbour, visible tiles).
/// - `Background`: work nobody waits for (offline copies, large previews, faces, checks). Only this class keeps a
///   thread on the efficiency cores and throttles its disk and network access; `Utility` still runs on the
///   performance cores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    UserInitiated,
    Utility,
    Background,
}

/// Tests only ([`background_as_utility`]): how many tests ask for `Background` to be set as `Utility` (several tests
/// of one process may lift and lower it independently).
static BACKGROUND_AS_UTILITY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Tests only: from now on [`set_priority`] sets `Utility` where `Background` is asked for (`false`: as usual again);
/// threads take it on their next [`set_priority`], the workers of [`background_pool`] at once. Background threads
/// stay on the efficiency cores, and the system's own background work (malware scan of fresh builds, Spotlight)
/// can take those few cores for minutes: the threads then get no processor time at all, although nothing waits
/// for anything (seen on a machine with two efficiency cores: a background thread got 0.02 s of computing in 11 s,
/// a utility thread at the same moment 9.2 s). A lock-up test that measures processor time would take that for a
/// lock-up, and a test with background work does not finish while the computer is busy with builds.
/// Counted: every `true` needs its `false`; the pool stays lifted while any test still asks for it.
pub fn background_as_utility(on: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    if on {
        BACKGROUND_AS_UTILITY.fetch_add(1, SeqCst);
    } else {
        let _ = BACKGROUND_AS_UTILITY.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1));
    }
    background_pool().broadcast(|_| background_priority());
}

thread_local! {
    /// What [`set_priority`] set last on this thread (`None`: never set, the system's default).
    static CURRENT: std::cell::Cell<Option<Priority>> = const { std::cell::Cell::new(None) };
}

/// What [`set_priority`] set last on this thread (`None`: never set).
pub fn current_priority() -> Option<Priority> {
    CURRENT.with(std::cell::Cell::get)
}

/// While this lives, a thread of the lowest class runs as [`Priority::Utility`] ([`not_starved`]).
#[must_use = "the thread goes back to the background when the guard is dropped"]
pub struct NotStarved {
    raised: bool,
    /// belongs to the thread it was made on
    _thread: std::marker::PhantomData<*const ()>,
}

/// For the short time a background thread holds something others wait for (the write lock of the library): on a busy
/// computer the lowest class may get no processor time for minutes, and everybody waiting would stand still as long.
/// Threads of the other classes keep theirs.
pub fn not_starved() -> NotStarved {
    let raised = current_priority() == Some(Priority::Background);
    if raised {
        set_priority(Priority::Utility);
    }
    NotStarved { raised, _thread: std::marker::PhantomData }
}

impl Drop for NotStarved {
    fn drop(&mut self) {
        // a priority set in the meantime stays
        if self.raised && current_priority() == Some(Priority::Utility) {
            set_priority(Priority::Background);
        }
    }
}

/// Set the priority of the calling thread (it may be raised or lowered again later).
pub fn set_priority(p: Priority) {
    let p = if p == Priority::Background && BACKGROUND_AS_UTILITY.load(std::sync::atomic::Ordering::Relaxed) > 0 { Priority::Utility } else { p };
    CURRENT.with(|c| c.set(Some(p)));
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn pthread_set_qos_class_self_np(qos: u32, rel: i32) -> i32;
        }
        let qos = match p {
            Priority::UserInitiated => 0x19,
            Priority::Utility => 0x11,
            Priority::Background => 0x09,
        };
        // SAFETY: affects only the own thread
        unsafe {
            pthread_set_qos_class_self_np(qos, 0);
        }
    }
    #[cfg(windows)]
    windows_priority(p);
    #[cfg(target_os = "linux")]
    linux_priority(p);
}

/// Windows: thread priority; `Background` additionally enters the background mode of the thread
/// (`THREAD_MODE_BACKGROUND_BEGIN`: low disk and memory priority, the counterpart of the macOS background QoS) and
/// asks for EcoQoS (power throttling: efficiency cores / low clock where the system has them). Leaving `Background`
/// ends both again.
#[cfg(windows)]
fn windows_priority(p: Priority) {
    use std::cell::Cell;
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, ThreadPowerThrottling, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };
    thread_local! {
        static IN_BACKGROUND: Cell<bool> = const { Cell::new(false) };
    }
    let background = p == Priority::Background;
    if IN_BACKGROUND.with(Cell::get) == background && background {
        return;
    }
    // SAFETY: pseudo handle of the own thread; the state struct lives during the call
    unsafe {
        let me = GetCurrentThread();
        if IN_BACKGROUND.with(Cell::get) && !background {
            SetThreadPriority(me, THREAD_MODE_BACKGROUND_END);
        }
        let state = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if background { THREAD_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        };
        SetThreadInformation(me, ThreadPowerThrottling, &state as *const _ as *const core::ffi::c_void, std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32);
        if background {
            // also sets the lowest scheduling priority
            SetThreadPriority(me, THREAD_MODE_BACKGROUND_BEGIN);
        } else {
            SetThreadPriority(me, if p == Priority::Utility { THREAD_PRIORITY_BELOW_NORMAL } else { THREAD_PRIORITY_NORMAL });
        }
    }
    IN_BACKGROUND.with(|c| c.set(background));
}

/// Linux: nice value of the thread (`setpriority` with the thread id: 0 / 5 / 10) and its disk
/// priority (`ioprio_set`: best effort / best effort low / idle). Without the right to raise priorities
/// (`RLIMIT_NICE`) a thread lowered once stays lowered; that only errs on the quiet side.
#[cfg(target_os = "linux")]
fn linux_priority(p: Priority) {
    const IOPRIO_CLASS_SHIFT: i32 = 13;
    const IOPRIO_CLASS_BE: i32 = 2;
    const IOPRIO_CLASS_IDLE: i32 = 3;
    const IOPRIO_WHO_PROCESS: i32 = 1;
    let (nice, io) = match p {
        Priority::UserInitiated => (0, (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | 4),
        Priority::Utility => (5, (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | 6),
        Priority::Background => (10, IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT),
    };
    // SAFETY: plain system calls on the own thread id
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, nice);
        libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, tid as libc::c_int, io);
    }
}

/// Number of efficiency cores (macOS on Apple silicon; 0 where there are none or it is unknown).
pub fn efficiency_cores() -> usize {
    #[cfg(target_os = "macos")]
    {
        let mut n: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>();
        // SAFETY: name is a C string, output buffer has the given length
        let r = unsafe { libc::sysctlbyname(c"hw.perflevel1.logicalcpu".as_ptr(), &mut n as *mut _ as *mut libc::c_void, &mut len, std::ptr::null_mut(), 0) };
        if r == 0 && n > 0 {
            return n as usize;
        }
    }
    0
}

/// Threads of the shared background pool: as many as there are efficiency cores (2–4), otherwise 2. Background work
/// runs there with [`Priority::Background`], so more threads would only wait for the same few cores.
pub fn background_threads() -> usize {
    efficiency_cores().clamp(2, 4)
}

/// Threads for the work the user is waiting for (global compute pool of the app): one per physical core. Measured: two
/// fewer (leaving the efficiency cores to the background pool) made paging through RAWs noticeably slower (the next
/// image was preloaded less often in time). The two pools do not compete: background work pauses while the user works
/// (`jobs::wait_for_foreground` in the app) and runs with the lowest priority, which the scheduler gives way at once.
///
/// Hyper-threads do not count: the computing is SIMD-heavy and gains little from a second thread on the same core,
/// but twice the threads keep every core busy and the fan loud (Intel and most Windows computers). On Apple silicon
/// physical and logical cores are the same. Never more than the system lets this process use.
pub fn foreground_threads() -> usize {
    threads_for(physical_cores(), host_cores().or_else(|| std::thread::available_parallelism().map(|n| n.get()).ok()))
}

/// Cores of the computer where the system interface cannot tell (WebAssembly: WASI has no call for it and the
/// standard library answers 1; the page passes `navigator.hardwareConcurrency` as `GRAINEO_CORES`). Natively `None`.
fn host_cores() -> Option<usize> {
    #[cfg(target_arch = "wasm32")]
    {
        std::env::var("GRAINEO_CORES").ok()?.trim().parse().ok().filter(|&n: &usize| n > 0)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// [`foreground_threads`] from the physical cores and the logical ones the process may use (pure, for tests).
pub fn threads_for(physical: Option<usize>, logical: Option<usize>) -> usize {
    let n = match (physical, logical) {
        (Some(p), Some(l)) => p.min(l),
        (Some(p), None) => p,
        (None, Some(l)) => l,
        (None, None) => 4,
    };
    n.max(2)
}


/// The one shared pool for work nobody waits for (offline copies, large previews after an edit, face search,
/// previews during a move): [`background_threads`] threads with [`Priority::Background`] – on macOS they stay on
/// the efficiency cores, so they neither slow down the work in front nor spin up the fans.
///
/// Hand work to it with [`background_run`], not with `install` directly.
pub fn background_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(background_threads())
            .thread_name(|i| format!("hintergrund-{i}"))
            .start_handler(|_| {
                crate::mark(crate::Pool::Background);
                background_priority();
            })
            .build()
            .expect("background thread pool")
    })
}

/// Run `f` in the background pool – one piece of work at a time ([`crate::Turn`]).
///
/// Several threads handing work to the small pool at once let its workers, while waiting for the parallel parts of
/// one photo, pick up the next photo on top of it: the photos then ran nested on the two efficiency cores, each one
/// holding its memory, and the first one finished only after all stacked ones (seen with offline copies of Quattro
/// files: 8 copies in 305 s at 58 s of processor time, once not within 10 minutes). Callers from outside the pool
/// (plain threads, workers of other pools) wait here for their turn; a worker of the pool runs `f` at once.
pub fn background_run<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    static TURN: crate::Turn = crate::Turn::new(crate::Pool::Background);
    static LISTED: std::sync::Once = std::sync::Once::new();
    LISTED.call_once(|| crate::register(TURN.gate()));
    TURN.run(background_pool(), f)
}


/// Memory pressure of the system (macOS: `kern.memorystatus_vm_pressure_level`; other systems: always `Normal`).
/// Test hook `GRAINEO_FAKE_PRESSURE=normal|warn|critical` (only with `GRAINEO_DATA_DIR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    Normal,
    Warn,
    Critical,
}

pub fn memory_pressure() -> Pressure {
    if std::env::var_os("GRAINEO_DATA_DIR").is_some() {
        match std::env::var("GRAINEO_FAKE_PRESSURE").as_deref() {
            Ok("normal") => return Pressure::Normal,
            Ok("warn") => return Pressure::Warn,
            Ok("critical") => return Pressure::Critical,
            _ => {}
        }
    }
    if let Some((probe, _)) = MEMORY_PROBE.get() {
        return match probe() {
            Some(free) if free < PROBE_CRITICAL => Pressure::Critical,
            Some(free) if free < PROBE_WARN => Pressure::Warn,
            _ => Pressure::Normal,
        };
    }
    memory_pressure_system()
}

/// Where the memory that matters is not the system's: the browser's computing core has a fixed address space of its
/// own (4 GB, WebAssembly), whatever the computer has. A probe gives the bytes left there; [`memory_available_now`] and
/// [`memory_pressure`] then answer from it (both modules install one: the core counts its allocations, the interface
/// reads the core's count). Without it the system is asked as before.
static MEMORY_PROBE: std::sync::OnceLock<(fn() -> Option<u64>, u64)> = std::sync::OnceLock::new();

/// Free bytes of a probe below which memory counts as short ([`Pressure::Warn`]) or critical.
const PROBE_WARN: u64 = 1_200_000_000;
const PROBE_CRITICAL: u64 = 600_000_000;

/// Answer memory questions from `probe` (once, at the start of a browser module; see [`MEMORY_PROBE`]); `space`: the
/// whole address space, which stands for the computer's memory in the sizes of caches ([`crate::physical_memory`]).
pub fn install_memory_probe(probe: fn() -> Option<u64>, space: u64) {
    let _ = MEMORY_PROBE.set((probe, space));
}

/// The address space of an installed probe (see [`install_memory_probe`]).
pub(crate) fn memory_space() -> Option<u64> {
    MEMORY_PROBE.get().map(|(_, space)| *space)
}

/// Is the memory of the work a fixed address space ([`install_memory_probe`], the browser's computing core) rather than
/// the computer's? The planning then keeps as few photos as on a computer with little memory.
pub fn memory_is_address_space() -> bool {
    MEMORY_PROBE.get().is_some()
}

#[cfg(target_os = "macos")]
fn memory_pressure_system() -> Pressure {
    let mut level: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: valid name, output into an int of the stated size
    let rc = unsafe {
        libc::sysctlbyname(c"kern.memorystatus_vm_pressure_level".as_ptr(), (&mut level as *mut libc::c_int).cast(), &mut size, std::ptr::null_mut(), 0)
    };
    if rc != 0 {
        return Pressure::Normal;
    }
    match level {
        2 => Pressure::Warn,
        4 => Pressure::Critical,
        _ => Pressure::Normal,
    }
}

#[cfg(not(target_os = "macos"))]
fn memory_pressure_system() -> Pressure {
    Pressure::Normal
}

#[cfg(target_os = "macos")]
pub fn sysctl_u64(name: &std::ffi::CStr) -> Option<u64> {
    let mut buf = [0u8; 8];
    let mut len = buf.len();
    // SAFETY: output buffer of `len` bytes; the value is a 32- or 64-bit integer
    if unsafe { libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    match len {
        4 => Some(u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as u64),
        8 => Some(u64::from_ne_bytes(buf)),
        _ => None,
    }
}


/// Free plus inactive and purgeable pages (what the system hands out without swapping).
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn available_memory() -> Option<u64> {
    let mut v: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: statistics structure with its size in natural_t units, as the call requires
    let r = unsafe { libc::host_statistics64(libc::mach_host_self(), libc::HOST_VM_INFO64, (&mut v as *mut libc::vm_statistics64).cast(), &mut count) };
    if r != 0 {
        return None;
    }
    // SAFETY: plain query
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    (page > 0).then(|| (v.free_count as u64 + v.inactive_count as u64 + v.purgeable_count as u64) * page as u64)
}

/// Physical processor cores (hyper-threads not counted), read once. `None` where the system does not tell.
pub fn physical_cores() -> Option<usize> {
    static CORES: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *CORES.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            sysctl_u64(c"hw.physicalcpu").map(|n| n as usize).filter(|&n| n > 0)
        }
        #[cfg(windows)]
        {
            windows_cores().0.filter(|&n| n > 0)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            None
        }
    })
}

/// Performance cores where the processor has two kinds (Apple silicon, hybrid Intel), otherwise all physical cores.
pub fn performance_cores() -> Option<usize> {
    #[cfg(target_os = "macos")]
    {
        if sysctl_u64(c"hw.nperflevels").is_some_and(|n| n >= 2) {
            if let Some(p) = sysctl_u64(c"hw.perflevel0.physicalcpu").filter(|&p| p > 0) {
                return Some(p as usize);
            }
        }
    }
    #[cfg(windows)]
    {
        if let (_, Some((p, _))) = windows_cores() {
            return Some(p);
        }
    }
    physical_cores()
}

/// Frees `v` so that its memory is there for the whole system at once. The allocator of macOS keeps large blocks it was
/// given back for the next allocations, and they count as taken: after work on large pictures as much again as what is
/// in use (measured in a focus stack: 2.9 GB taken, 1.5 GB in use). Elsewhere this is `drop`.
pub fn give_back<T: Copy>(mut v: Vec<T>) {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: a value of the system
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
        let from = (v.as_mut_ptr() as usize).next_multiple_of(page);
        let to = (v.as_mut_ptr() as usize + v.capacity() * size_of::<T>()) / page * page;
        v.clear();
        if to > from {
            // SAFETY: whole pages of the block of `v`, which nothing reads any more; a page that is written again later
            // (by the next owner of the block) keeps what is written
            unsafe { libc::madvise(from as *mut libc::c_void, to - from, libc::MADV_FREE_REUSABLE) };
        }
    }
    drop(v);
}

/// Memory the system can hand out now without swapping (cheap; for decisions while working). `None` where unknown.
/// Test hook `GRAINEO_FAKE_FREE_MEM=<GB>` (only with `GRAINEO_DATA_DIR`).
pub fn memory_available_now() -> Option<u64> {
    if std::env::var_os("GRAINEO_DATA_DIR").is_some() {
        if let Some(gb) = std::env::var("GRAINEO_FAKE_FREE_MEM").ok().and_then(|v| v.parse::<f64>().ok()) {
            return Some((gb * 1e9) as u64);
        }
    }
    if let Some((probe, _)) = MEMORY_PROBE.get() {
        return probe();
    }
    #[cfg(target_os = "macos")]
    {
        available_memory()
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: zeroed structure carrying its own length
        (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullAvailPhys)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}


/// Physical cores and, on hybrid processors, (performance, efficiency) cores.
#[cfg(windows)]
pub fn windows_cores() -> (Option<usize>, Option<(usize, usize)>) {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX};
    let mut len = 0u32;
    // SAFETY: first call only asks for the length
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return (None, None);
    }
    // one whole record more than asked for: a field read of the last (shorter) record never leaves the buffer
    let record = std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
    let mut buf = vec![0u64; (len as usize + record).div_ceil(8)];
    // SAFETY: buffer of at least `len` bytes, 8-byte aligned
    if unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buf.as_mut_ptr().cast(), &mut len) } == 0 {
        return (None, None);
    }
    let len = len as usize;
    let bytes = buf.as_ptr() as *const u8;
    let mut classes = Vec::new();
    let mut off = 0usize;
    while off + std::mem::size_of::<u32>() * 2 <= len {
        let rec = bytes.wrapping_add(off) as *const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX;
        // SAFETY: `off < len` and the buffer reaches `record` bytes beyond `len`, so every field of a record starting
        // at `off` lies inside it; fields are read by value through raw pointers (no reference to a record that may be
        // shorter than the type), unaligned reads to be safe
        let (relationship, size) = unsafe { (std::ptr::addr_of!((*rec).Relationship).read_unaligned(), std::ptr::addr_of!((*rec).Size).read_unaligned() as usize) };
        if size == 0 || off + size > len {
            break;
        }
        if relationship == RelationProcessorCore {
            // SAFETY: as above; the union holds a processor record for this relationship
            classes.push(unsafe { std::ptr::addr_of!((*rec).Anonymous.Processor.EfficiencyClass).read_unaligned() });
        }
        off += size;
    }
    if classes.is_empty() {
        return (None, None);
    }
    let top = *classes.iter().max().unwrap_or(&0);
    let kinds = (classes.iter().any(|&c| c != top)).then(|| {
        let p = classes.iter().filter(|&&c| c == top).count();
        (p, classes.len() - p)
    });
    (Some(classes.len()), kinds)
}


/// Processor time of the whole system so far: (busy, total) in system ticks, summed over all cores. The share busy
/// between two readings is `Δbusy / Δtotal`.
pub fn system_cpu_ticks() -> Option<(u64, u64)> {
    #[cfg(target_os = "macos")]
    #[allow(deprecated)]
    {
        let mut info: libc::host_cpu_load_info = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        // SAFETY: structure with its size in natural_t units
        let r = unsafe { libc::host_statistics(libc::mach_host_self(), libc::HOST_CPU_LOAD_INFO, (&mut info as *mut libc::host_cpu_load_info).cast(), &mut count) };
        if r != 0 {
            return None;
        }
        let t = info.cpu_ticks.map(|v| v as u64);
        let idle = t[libc::CPU_STATE_IDLE as usize];
        let total: u64 = t.iter().sum();
        Some((total - idle, total))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetSystemTimes;
        let (mut idle, mut kernel, mut user): (FILETIME, FILETIME, FILETIME) = Default::default();
        // SAFETY: three output values
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let v = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        // kernel time includes the idle time
        let total = v(kernel) + v(user);
        Some((total.saturating_sub(v(idle)), total))
    }
    #[cfg(target_os = "linux")]
    {
        // first line of /proc/stat: "cpu  user nice system idle iowait irq softirq steal …" (ticks, all cores)
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        linux_cpu_line(stat.lines().next()?)
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    None
}

/// (busy, total) from the summary line of `/proc/stat`; idle and waiting for the disk count as not busy.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_cpu_line(line: &str) -> Option<(u64, u64)> {
    let v: Vec<u64> = line.strip_prefix("cpu ")?.split_whitespace().take(8).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    let total: u64 = v.iter().sum();
    Some((total.saturating_sub(idle), total))
}

/// Share (0–1) of the whole processor that was busy between two [`system_cpu_ticks`] readings.
pub fn busy_share(before: (u64, u64), after: (u64, u64)) -> Option<f64> {
    let total = after.1.checked_sub(before.1)?;
    let busy = after.0.checked_sub(before.0)?;
    (total > 0).then(|| (busy as f64 / total as f64).clamp(0.0, 1.0))
}

/// Processor time (user + system, seconds) this process has used so far; for measurements and lock-up checks.
pub fn cpu_seconds() -> Option<f64> {
    #[cfg(unix)]
    {
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
        (r == 0).then(|| t(u.ru_utime) + t(u.ru_stime))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let (mut created, mut exited, mut kernel, mut user): (FILETIME, FILETIME, FILETIME, FILETIME) = Default::default();
        // SAFETY: pseudo handle of the own process, four output values
        let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) } != 0;
        // 100-ns units
        let v = |f: FILETIME| (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64) as f64 / 1e7;
        ok.then(|| v(kernel) + v(user))
    }
    #[cfg(not(any(unix, windows)))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`background_as_utility`] switches the class for the whole process: the tests that look at it run one at a time.
    static CLASS_SWITCH: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn linux_cpu_summary_line() {
        // user nice system idle iowait irq softirq steal guest guest_nice
        assert_eq!(linux_cpu_line("cpu  100 0 50 800 50 0 0 0 0 0"), Some((150, 1000)));
        assert_eq!(linux_cpu_line("cpu0 1 2 3 4"), None);
        assert_eq!(linux_cpu_line("cpu  1 2"), None);
    }

    /// Tests lift the background pool to utility and back; its workers follow at once.
    #[cfg(target_os = "macos")]
    #[test]
    fn background_pool_can_run_as_utility_for_tests() {
        let _one = CLASS_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        extern "C" {
            fn qos_class_self() -> u32;
        }
        // SAFETY: reads the calling thread's class
        let qos = || background_pool().broadcast(|_| unsafe { qos_class_self() });
        assert!(qos().iter().all(|&q| q == 0x09), "background");
        background_as_utility(true);
        let lifted = qos();
        background_as_utility(false);
        assert!(lifted.iter().all(|&q| q == 0x11), "utility while lifted: {lifted:x?}");
        assert!(qos().iter().all(|&q| q == 0x09), "background again");
    }

    /// A background thread is lifted while the guard lives and goes back; other threads and a priority set in the
    /// meantime stay as they are.
    #[test]
    fn background_thread_is_lifted_only_while_it_holds_something() {
        let _one = CLASS_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        std::thread::spawn(|| {
            let current = current_priority;
            drop(not_starved());
            assert_eq!(current(), None, "never set: untouched");
            set_priority(Priority::UserInitiated);
            {
                let _g = not_starved();
                assert_eq!(current(), Some(Priority::UserInitiated), "never lowered");
            }
            set_priority(Priority::Background);
            {
                let _g = not_starved();
                assert_eq!(current(), Some(Priority::Utility));
            }
            assert_eq!(current(), Some(Priority::Background), "back again");
            {
                let _g = not_starved();
                set_priority(Priority::UserInitiated);
            }
            assert_eq!(current(), Some(Priority::UserInitiated), "set in the meantime: stays");
        })
        .join()
        .unwrap();
    }

    #[test]
    fn threads_follow_physical_cores() {
        // Intel with hyper-threading: 4 cores, 8 logical → 4
        assert_eq!(threads_for(Some(4), Some(8)), 4);
        // Apple silicon: physical = logical
        assert_eq!(threads_for(Some(10), Some(10)), 10);
        // the process may use fewer (container, affinity) → those
        assert_eq!(threads_for(Some(8), Some(3)), 3);
        // unknown physical cores: the logical ones as before
        assert_eq!(threads_for(None, Some(6)), 6);
        assert_eq!(threads_for(None, None), 4);
        assert_eq!(threads_for(Some(1), Some(1)), 2);
        assert!(foreground_threads() >= 2);
    }
}
